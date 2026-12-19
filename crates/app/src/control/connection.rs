//! The socket's threads: one accepts connections, and each connection gets a thread of its own, which reads its
//! call, hands it to the app, and writes the answer back. A slow client never holds up another, and none holds up a
//! frame. A call about the store alone, `content_put`, `content_part`, `content_has` and `content_get`, the thread
//! answers itself, and so it answers an `events` call that waited for an event in vain, with the empty page the app
//! left it, at the call's deadline: the app keeps no timer of its own for it. While such a call waits, a second
//! thread blocks on reading the socket, to notice the client's end closing, mark the call, and wake the app, which
//! drops it in that frame ([`notice_left`]).
//!
//! Once the thread has written the answer to an `events` call, it tells the app what it wrote, and wakes it: the
//! events of the page are given to the session's agent only then ([`Paging`], canvas #46). A page the thread never
//! wrote, such as the app's answer to a call whose wait the thread had answered already, gives nothing.
//!
//! A `watch` keeps its connection after the answer ([`follow`]): the thread writes each event the app hands it as a
//! line, blocked on its channel in between, notes the newest it wrote, and wakes the app once it has written what it
//! had, for the app to give them to the agent; and a second thread blocks on reading the socket, to notice the
//! client's end closing, mark the watch, and wake the app, which drops it in that frame. The watch ends when the app
//! lets go of it: with a last line that says why when it fell behind or its client closed its sending side, with none
//! when the canvas ends.

use std::io::{self, BufReader, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};
use std::{process, thread};

use bevy::log::warn;
use symbios_canvas_protocol::{
    Answer, Call, Change, Code, ContentHash, ContentKept, ContentLacking, ContentPartKept,
    ContentRead, Failure, HeldContent, Id, ItemCut, MAX_CONTENT_BYTES, MAX_LINE_BYTES,
    MAX_WAIT_SECS, MAX_WATCH_QUEUE, Request, read_call, read_line,
};

use super::{
    CallState, Connections, Envelope, Kept, Waiting, Waker, Watch, WatchLine, WatchState, Written,
};
use crate::items;
use crate::shown;
use crate::store::Store;

/// How long a connection may take to send its call, and to take in its answer. The command line does both at once.
const READ_WITHIN: Duration = Duration::from_secs(10);

/// How long the accepting thread rests after a connection it could not take, such as when the process has no file
/// descriptors left, so that it does not spin.
const ACCEPT_REST: Duration = Duration::from_millis(100);

/// Accepts connections on `listener` for as long as the process runs, each served on a thread of its own and
/// counted in `connections` until it has been served. What a put brings is kept in `store`.
pub(super) fn accept(
    listener: UnixListener,
    calls: mpsc::Sender<Envelope>,
    waker: Waker,
    connections: Connections,
    store: Store,
) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                warn!("control socket: a connection could not be taken: {error}");
                thread::sleep(ACCEPT_REST);
                continue;
            }
        };
        // Counted before its thread starts, so that an ending canvas never finds it uncounted. A thread that cannot
        // start drops its count with it.
        let counted = connections.count_in();
        let calls = calls.clone();
        let waker = waker.clone();
        let store = store.clone();
        let watched = connections.clone();
        let spawned = thread::Builder::new()
            .name("canvas-connection".into())
            .spawn(move || {
                serve(&stream, &calls, &waker, &store, &watched);
                drop(counted);
            });
        if let Err(error) = spawned {
            warn!("control socket: no thread for a connection: {error}");
        }
    }
}

/// Serves one connection: one call, one answer, and for a `watch` that the app took, its events after it. A watch's
/// reader going is noted in `connections`, for the app, and so is what the answer to an `events` call wrote.
fn serve(
    stream: &UnixStream,
    calls: &mpsc::Sender<Envelope>,
    waker: &Waker,
    store: &Store,
    connections: &Connections,
) {
    let Some(Answered {
        answer,
        following,
        paging,
    }) = answer(stream, calls, waker, store, connections)
    else {
        return;
    };
    let written = write_answer(stream, &answer);
    if let Some(paging) = paging {
        paging.done(stream, &answer, written.is_ok());
    }
    match following {
        Some(following) if answer.is_ok() && written.is_ok() => follow(stream, &following),
        // The app may have kept the watch already: it drops it in the frame this wakes.
        Some(following) => {
            following.marks.state.end();
            following.marks.reader_gone();
        }
        // INTENTIONAL: a client that went before its answer has nobody left to tell.
        None => {}
    }
}

/// The answer to a call, with what follows it: for a `watch`, its events; for an `events` call, what its connection
/// tells the app once the answer is written.
struct Answered {
    answer: Answer,
    following: Option<Following>,
    paging: Option<Paging>,
}

impl From<Answer> for Answered {
    fn from(answer: Answer) -> Self {
        Self {
            answer,
            following: None,
            paging: None,
        }
    }
}

/// An `events` call's side of its connection (canvas #46): its session, whether it peeks, and for a call that waits,
/// what the thread that notices its client going shares with the app. Once the answer is written, the app is told
/// what it held, and woken: an event is given to the agent only once its line was written to the agent's connection.
struct Paging {
    session: Id,
    peek: bool,
    caller: Option<Arc<CallState>>,
    connections: Connections,
    waker: Waker,
}

impl Paging {
    /// The paging of `call`, when it is an `events` call with a session, and so is answered with a page; for one that
    /// waits as `wait` says, a thread of its own reads `stream` until the client's end closes ([`notice_left`]). The
    /// read timeout goes, as the call may wait longer than it, and nothing else reads the connection from now on.
    fn of(
        call: &Call,
        wait: Option<&Waiting>,
        stream: &UnixStream,
        waker: &Waker,
        connections: &Connections,
    ) -> Option<Self> {
        let Request::Events { peek, .. } = call.request else {
            return None;
        };
        let session = call.session.clone()?;
        let caller = wait.map(|wait| {
            let caller = wait.caller.clone();
            match (stream.set_read_timeout(None), stream.try_clone()) {
                (Ok(()), Ok(reading)) => {
                    let noticing = (caller.clone(), waker.clone(), connections.clone());
                    let spawned = thread::Builder::new()
                        .name("canvas-call-reader".into())
                        .spawn(move || notice_left(&reading, &noticing.0, &noticing.1, &noticing.2));
                    if let Err(error) = spawned {
                        warn!(
                            "control socket: no thread to notice the client of a waiting call going; it counts as \
                             waiting until its wait is over: {error}"
                        );
                    }
                }
                (Err(error), _) | (_, Err(error)) => warn!(
                    "control socket: the client of a waiting call going is not noticed, as its connection could not \
                     be read from another thread; it counts as waiting until its wait is over: {error}"
                ),
            }
            caller
        });
        Some(Self {
            session,
            peek,
            caller,
            connections: connections.clone(),
            waker: waker.clone(),
        })
    }

    /// Done with the call once its `answer` was written, or failed to be: the thread that notices its client going
    /// ends, as the connection shuts down; and an answer `written` that is a page tells the app what it held, and
    /// wakes it.
    fn done(self, stream: &UnixStream, answer: &Answer, written: bool) {
        if let Some(caller) = &self.caller {
            // Marked first, so that the reading thread, which this shutdown wakes, takes it for no client going.
            caller.end();
            // INTENTIONAL: a socket the client closed first is closed already.
            let _ = stream.shutdown(Shutdown::Both);
        }
        let Answer::Done(page) = answer else {
            return;
        };
        if !written {
            return;
        }
        let numbers = |at: Option<&serde_json::Value>| at.and_then(|event| event["seq"].as_u64());
        let events = page["events"]
            .as_array()
            .and_then(|events| Some((numbers(events.first())?, numbers(events.last())?)));
        self.connections.wrote(Written {
            session: self.session,
            events: events.filter(|_| !self.peek),
        });
        self.waker.wake();
    }
}

/// Reads the connection of an `events` call that waits until the client's end closes, or the connection is done with
/// the call and shuts down. Reading to its end, or a read that fails, marks the call's client gone, and wakes the
/// app, for which the call counts as waiting and listening no more from that frame. The call is still answered as
/// before: a client that closed only its sending side, as `socat` does after a call, reads its page, and for one that
/// closed the whole connection the write fails, which gives nothing. A call its own connection is done with is left
/// alone. A client sends nothing after its call; whatever it sends is passed over.
fn notice_left(
    mut reading: &UnixStream,
    caller: &CallState,
    waker: &Waker,
    connections: &Connections,
) {
    let mut passed_over = [0_u8; 256];
    loop {
        match reading.read(&mut passed_over) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    if caller.has_ended() {
        return;
    }
    caller.client_gone();
    connections.caller_went();
    waker.wake();
}

/// A `watch`'s side of its connection: the events the app sends, and what the two tell each other.
struct Following {
    lines: mpsc::Receiver<WatchLine>,
    marks: Marks,
}

/// How a watch's connection marks the watch for the app, from either of its threads: the mark, then a note that a
/// reader went, then a wake, so that the app drops the watch in the frame the wake brings
/// ([`super::hear_connections`]).
#[derive(Clone)]
struct Marks {
    state: Arc<WatchState>,
    waker: Waker,
    connections: Connections,
}

impl Marks {
    /// Marks the watch's reader gone, and tells the app.
    fn reader_gone(&self) {
        self.state.reader_gone();
        self.tell_the_app();
    }

    /// Marks the watch closed by its client, and tells the app.
    fn client_closed(&self) {
        self.state.client_closed();
        self.tell_the_app();
    }

    fn tell_the_app(&self) {
        self.connections.reader_went();
        self.waker.wake();
    }
}

/// The answer to the call on `stream`, with the events that follow it for a `watch`, and what its connection tells
/// the app once it is written for an `events` call; or `None` for a connection that ended without a word, which is
/// how a client checks that a canvas answers.
fn answer(
    stream: &UnixStream,
    calls: &mpsc::Sender<Envelope>,
    waker: &Waker,
    store: &Store,
    connections: &Connections,
) -> Option<Answered> {
    if let Err(error) = stream
        .set_read_timeout(Some(READ_WITHIN))
        .and_then(|()| stream.set_write_timeout(Some(READ_WITHIN)))
    {
        return Some(
            Answer::from(Failure::new(
                Code::Io,
                format!("the canvas could not set up the connection: {error}"),
                "try again",
            ))
            .into(),
        );
    }
    let line = match read_line(&mut BufReader::new(stream), MAX_LINE_BYTES) {
        Ok(Some(line)) => line,
        Ok(None) => return None,
        Err(failure) => return Some(Answer::from(failure).into()),
    };
    let call = match read_call(&line) {
        Ok(call) => call,
        Err(failure) => return Some(Answer::from(failure).into()),
    };
    if let Some(answer) = answer_here(&call, store) {
        return Some(answer.into());
    }
    Some(match prepare(&call, store) {
        Ok(kept) => {
            let may_cut = kept
                .as_ref()
                .map_or_else(Vec::new, |kept| may_cut(&call.request, kept));
            let wait = waiting(&call.request);
            let paging = Paging::of(&call, wait.as_ref(), stream, waker, connections);
            let (answer, following) = ask_the_app(call, kept, wait, calls, waker, connections);
            Answered {
                answer: saying_cut(answer, &may_cut, store),
                following,
                paging,
            }
        }
        Err(failure) => Answer::from(failure).into(),
    })
}

/// The items a call puts that may leave out some of their content once they are drawn, each with its content as the
/// board will hold it (canvas #82): those [`shown::may_cut`] names by what the board holds alone, so for the usual
/// call none. The last word of a patch on an item counts: its last put of it, and none once it removes it.
fn may_cut(request: &Request, kept: &Kept) -> Vec<(Id, HeldContent)> {
    let mut found: Vec<(Id, HeldContent)> = Vec::new();
    let mut note = |id: &Id, content: Option<&HeldContent>| {
        found.retain(|(noted, _)| noted != id);
        if let Some(content) = content.filter(|content| shown::may_cut(content)) {
            found.push((id.clone(), content.clone()));
        }
    };
    match kept {
        Kept::Item(held) => note(&held.id, Some(&held.content)),
        Kept::Items(held) => {
            for held in held {
                note(&held.id, Some(&held.content));
            }
        }
        Kept::Changes(kept) => {
            if let Request::BoardPatch { changes, .. } = request {
                for (change, kept) in changes.iter().zip(kept) {
                    match (change, kept) {
                        (_, Ok(Some(held))) => note(&held.id, Some(&held.content)),
                        (Change::Remove(id), _) => note(id, None),
                        _ => {}
                    }
                }
            }
        }
    }
    found
}

/// The answer the app gave to a change, saying as its `cut` what the items of `may_cut` leave out of their contents
/// once they are drawn (canvas #82, [`shown::cut_put`]), so that an agent learns it without a picture: read from the
/// store on this thread, after the app answered, so that it holds up no frame, and only for a change that worked and
/// changed its board. An `item_put` always writes its item; a document and a patch say whether they changed theirs.
/// Any other answer is given as it came.
fn saying_cut(mut answer: Answer, may_cut: &[(Id, HeldContent)], store: &Store) -> Answer {
    if may_cut.is_empty() {
        return answer;
    }
    if let Answer::Done(serde_json::Value::Object(result)) = &mut answer
        && result
            .get("changed")
            .is_none_or(|changed| changed.as_bool() == Some(true))
    {
        let cut: Vec<ItemCut> = may_cut
            .iter()
            .filter_map(|(item, content)| {
                let cut = shown::cut_put(store, content);
                (!cut.is_none()).then(|| ItemCut {
                    item: item.clone(),
                    cut,
                })
            })
            .collect();
        if !cut.is_empty()
            && let Ok(cut) = serde_json::to_value(cut)
        {
            result.insert("cut".to_owned(), cut);
        }
    }
    answer
}

/// The answer to a call about the store alone, which this thread gives without the app, so that keeping a content
/// or looking for one never waits for a frame, nor holds one up; `None` for any other call.
fn answer_here(call: &Call, store: &Store) -> Option<Answer> {
    match &call.request {
        Request::ContentPut { bytes } => Some(match put_content(store, bytes.as_slice()) {
            Ok(kept) => Answer::done(kept),
            Err(failure) => failure.into(),
        }),
        Request::ContentPart {
            hash,
            size,
            offset,
            bytes,
        } => Some(
            match store.put_part(hash, *size, *offset, bytes.as_slice()) {
                Ok(received) => Answer::done(ContentPartKept {
                    hash: hash.clone(),
                    size: *size,
                    received,
                }),
                Err(failure) => failure.into(),
            },
        ),
        Request::ContentHas { hashes } => Some(Answer::done(ContentLacking {
            lacking: store.lacking(hashes),
        })),
        Request::ContentGet { hash, offset } => {
            Some(read_content(store, hash, offset.unwrap_or(0)))
        }
        _ => None,
    }
}

/// A part of the store's content `hash` from `offset` on, at most [`MAX_CONTENT_BYTES`] of it, as a `content_get`
/// answers it (canvas #81): what the person handed over, or any other content of the store.
fn read_content(store: &Store, hash: &ContentHash, offset: u64) -> Answer {
    match store.read_part(hash.as_str(), offset, MAX_CONTENT_BYTES) {
        Ok((bytes, size)) => Answer::done(ContentRead {
            hash: hash.clone(),
            size,
            offset,
            bytes: bytes.into(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Failure::new(
            Code::NoSuchContent,
            format!("the canvas's store holds no content {hash}"),
            "a content is kept while a board names it, and for an hour after it was put or used; of what only \
             `handed` events name, the newest 2 GiB are kept: read what the person hands over into a file of your \
             own, or ask them to hand it over again",
        )
        .into(),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Failure::new(
            Code::BadRequest,
            format!("the content {hash} is not read from {offset}: {error}"),
            "ask from 0, and then from where the bytes of each answer end, until they reach `size`",
        )
        .into(),
        Err(error) => Failure::new(
            Code::Io,
            format!("the canvas could not read the content {hash} from its store: {error}"),
            "the canvas's log may say more",
        )
        .into(),
    }
}

/// Keeps `bytes` in the store, within [`MAX_CONTENT_BYTES`], which a call line may carry more than.
fn put_content(store: &Store, bytes: &[u8]) -> Result<ContentKept, Failure> {
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the content holds {} bytes, past the cap of {MAX_CONTENT_BYTES}",
                bytes.len()
            ),
            "show less at once: scale an image down, or split a text or a table over several items",
        ));
    }
    Ok(ContentKept {
        hash: store.put(bytes)?,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

/// What this thread does for a call before the app sees it, so that it never holds up a frame: an `item_put`'s
/// content is checked, an image decoded, and kept in the store; a `board_apply`'s document is checked whole, and
/// each of its items kept so; and each item a `board_patch` puts is kept so, or its problem noted for the board to
/// tell with the rest. A call without a session keeps nothing.
///
/// What a call keeps goes into the store as one batch (canvas #83): written as each item is kept, and made durable
/// together before this answers, so that the app, which writes the revision, is handed only contents that are on
/// the disk. A call that is refused here leaves nothing of its own in the store, but one whose file could not be
/// moved into its place: the others it brought stay there, as contents nothing names
/// ([`Batch::settle`](crate::store::Batch::settle)).
fn prepare(call: &Call, store: &Store) -> Result<Option<Kept>, Failure> {
    let batch = store.batch();
    let kept = match &call.request {
        Request::ItemPut { item, .. } => {
            call.require_session()?;
            Kept::Item(Box::new(items::keep(&batch, item)?))
        }
        Request::BoardApply {
            title,
            items: document,
            layout,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
            ..
        } => {
            call.require_session()?;
            Kept::Items(items::keep_document(
                &batch,
                title.as_deref(),
                document,
                layout.as_ref(),
                state,
                (keys, when, clocks),
                (tracks, transitions),
            )?)
        }
        Request::BoardPatch { changes, .. } => {
            call.require_session()?;
            Kept::Changes(items::keep_patch(&batch, changes)?)
        }
        _ => return Ok(None),
    };
    batch.settle()?;
    Ok(Some(kept))
}

/// Hands `call` to the app, wakes its loop, and waits for the answer it gives in its next frame: up to
/// [`Request::answer_within`]. An `events` call that asks to wait, as `wait` says ([`waiting`]), is answered by its
/// session's next event, or at its deadline with the empty page the app left for it, which this thread answers
/// itself. A `watch` comes with the channel its events go down, whose other end comes back with the answer, with what
/// the connection needs to tell the app that its reader went: `waker`, and `connections`.
fn ask_the_app(
    call: Call,
    kept: Option<Kept>,
    wait: Option<Waiting>,
    calls: &mpsc::Sender<Envelope>,
    waker: &Waker,
    connections: &Connections,
) -> (Answer, Option<Following>) {
    let (watch, following) = match call.request {
        Request::Watch { .. } => {
            let (lines, received) = mpsc::channel();
            let state = Arc::new(WatchState::default());
            let following = Following {
                lines: received,
                marks: Marks {
                    state: state.clone(),
                    waker: waker.clone(),
                    connections: connections.clone(),
                },
            };
            (Some(Watch { lines, state }), Some(following))
        }
        _ => (None, None),
    };
    (ask(call, kept, wait, watch, calls, waker), following)
}

/// [`ask_the_app`], but for the channel of a `watch`: the answer.
fn ask(
    call: Call,
    kept: Option<Kept>,
    wait: Option<Waiting>,
    watch: Option<Watch>,
    calls: &mpsc::Sender<Envelope>,
    waker: &Waker,
) -> Answer {
    let command = call.request.command();
    let within = call.request.answer_within();
    let deadline = Instant::now() + within;
    let (reply, answer) = mpsc::channel();
    let envelope = Envelope {
        call,
        kept,
        reply,
        wait: wait.clone(),
        watch,
    };
    if calls.send(envelope).is_err() {
        return stopped_before_answering(command);
    }
    waker.wake();
    if let Some(Waiting { until, empty, .. }) = &wait {
        match answer.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(answer) => return answer,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(page) = empty.get() {
                    return page.clone();
                }
                // The app has not taken the call yet, as a long frame holds it up: it answers it once it does.
            }
            // The app lets go of a waiting call once its wait is over, and of every call as it ends.
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return match empty.get() {
                    Some(page) if Instant::now() >= *until => page.clone(),
                    _ => stopped_before_answering(command),
                };
            }
        }
    }
    let answer = answer.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    // A call whose wait was over by the time the app took it: the app left the empty page, and keeps no reply.
    if answer.is_err()
        && let Some(page) = wait.as_ref().and_then(|wait| wait.empty.get())
    {
        return page.clone();
    }
    match answer {
        Ok(answer) => answer,
        // The process id is in the answer itself, as a canvas that keeps a call waiting this long may answer
        // nothing else either.
        Err(mpsc::RecvTimeoutError::Timeout) => Failure::new(
            Code::Internal,
            format!(
                "the canvas (pid {}) did not answer `{command}` within {} s",
                process::id(),
                within.as_secs()
            ),
            format!(
                "this is a bug in the canvas: report it with the command; if it answers nothing any more, end it \
                 with `kill {}` and run `canvas start`",
                process::id()
            ),
        )
        .into(),
        Err(mpsc::RecvTimeoutError::Disconnected) => stopped_before_answering(command),
    }
}

/// How an `events` call that asks to wait does so: until its `wait_secs` from now, up to [`MAX_WAIT_SECS`]. `None` for
/// one that asks not to wait, and for any other call.
fn waiting(request: &Request) -> Option<Waiting> {
    match request {
        Request::Events { wait_secs, .. } if *wait_secs > 0 => Some(Waiting {
            until: Instant::now() + Duration::from_secs(u64::from((*wait_secs).min(MAX_WAIT_SECS))),
            empty: Arc::new(OnceLock::new()),
            caller: Arc::new(CallState::default()),
        }),
        _ => None,
    }
}

fn stopped_before_answering(command: &str) -> Answer {
    Failure::new(
        Code::NotRunning,
        format!("the canvas stopped before it answered `{command}`"),
        "start it again with `canvas start`",
    )
    .into()
}

fn write_answer(stream: &UnixStream, answer: &Answer) -> io::Result<()> {
    write_line(
        stream,
        &serde_json::to_vec(answer).map_err(io::Error::other)?,
    )
}

/// Writes `line` and its line end to `stream` in one write, so that the client reads it whole as soon as it can.
fn write_line(mut stream: &UnixStream, line: &[u8]) -> io::Result<()> {
    let mut whole = Vec::with_capacity(line.len() + 1);
    whole.extend_from_slice(line);
    whole.push(b'\n');
    stream.write_all(&whole)?;
    stream.flush()
}

/// Writes a watch's events as the app sends them, each as it comes, until the app lets go of the watch: then a last
/// line that says why, when it fell behind or, failing that, when its client closed its sending side; and the
/// connection closes. The client's end closing is noticed by a thread of its own ([`notice_gone`]); a write that
/// fails marks the watch gone too, and ends it at once.
///
/// Each line written is noted in the watch's state, and once it has written every line it had, it wakes the app, which
/// gives the events written to the session's agent (canvas #46): a line on the channel that was not written is not
/// given. As it ends, it wakes the app once more, which takes the last of them.
///
/// No read and no write is timed any more ([`unlimited`]): a watch may go on for hours with nothing to say, and a
/// reader that pauses blocks only this thread, while the app holds the events that come, up to [`MAX_WATCH_QUEUE`],
/// and then lets go of the watch as fallen behind. When the reader reads again, it gets the events held and then the
/// line that says it fell behind. A reader that never reads again keeps this thread blocked until it closes the
/// connection or the canvas ends.
fn follow(stream: &UnixStream, following: &Following) {
    let marks = &following.marks;
    let state = &marks.state;
    match (unlimited(stream), stream.try_clone()) {
        (Ok(()), Ok(reading)) => {
            let noticing = marks.clone();
            let spawned = thread::Builder::new()
                .name("canvas-watch-reader".into())
                .spawn(move || notice_gone(&reading, &noticing));
            if let Err(error) = spawned {
                warn!(
                    "control socket: no thread to notice a watch's reader going; it is noticed at its next \
                     event: {error}"
                );
            }
        }
        (Err(error), _) | (_, Err(error)) => warn!(
            "control socket: a watch's reader going is noticed only at its next event, as its connection could \
             not be read from another thread: {error}"
        ),
    }
    let mut last = None;
    let mut written = true;
    'batches: for line in &following.lines {
        let mut line = Some(line);
        while let Some(next) = line.take() {
            let mut wrote = |seq: u64, json: &str| {
                write_line(stream, json.as_bytes())?;
                state.wrote(seq);
                last = Some(seq);
                io::Result::Ok(())
            };
            let wrote = match next {
                WatchLine::Kept(backlog) => backlog
                    .lines()
                    .try_for_each(|(seq, json)| wrote(seq, &json)),
                WatchLine::New { seq, json } => {
                    state.took_one();
                    wrote(seq, &json)
                }
            };
            if wrote.is_err() {
                written = false;
                break 'batches;
            }
            line = following.lines.try_recv().ok();
        }
        // Every line it had is written: the app gives them to the agent in the frame this wakes.
        marks.waker.wake();
    }
    if !written {
        marks.reader_gone();
    } else if state.fell_behind() {
        // INTENTIONAL: a reader that went meanwhile has nobody left to tell.
        let _ = write_answer(stream, &fell_behind(last).into());
    } else if state.is_closed() {
        // INTENTIONAL: as above; a client that closed the whole connection, not only its sending side, fails it.
        let _ = write_answer(stream, &closed_by_its_caller(last).into());
    }
    // Marked first, so that the reading thread, which this shutdown wakes, takes it for no client closing.
    state.end();
    // The reading thread's copy of the socket would keep it open: this ends it for both, and the client reads its end.
    // INTENTIONAL: a socket the client closed first is closed already.
    let _ = stream.shutdown(Shutdown::Both);
    // The app takes the last lines written, and lets go of the watch's state.
    marks.waker.wake();
}

/// Lets a watch's connection wait as long as it takes, both ways, from the answer on: its reads, which wait for the
/// client's end to close, and its writes, which wait for a reader that pauses. Other calls keep their timeouts.
fn unlimited(stream: &UnixStream) -> io::Result<()> {
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)
}

/// What a watch's last line says it sent; `last`, the last event its connection sent.
fn sent(last: Option<u64>) -> String {
    match last {
        Some(seq) => format!("the last event it sent was {seq}"),
        None => "it sent no event".to_owned(),
    }
}

/// The last line of a watch that fell behind; `last`, the last event its connection sent.
fn fell_behind(last: Option<u64>) -> Failure {
    Failure::new(
        Code::FellBehind,
        format!(
            "the watch fell behind, as the canvas held {} events for it that it could not send yet, and ends; {}",
            thousands(MAX_WATCH_QUEUE),
            sent(last)
        ),
        "read the lines as they come, and watch again from the last `seq` read, with `canvas watch --since <seq>`",
    )
}

/// The last line of a watch whose caller closed its sending side of the connection; `last`, the last event its
/// connection sent.
fn closed_by_its_caller(last: Option<u64>) -> Failure {
    Failure::new(
        Code::BadRequest,
        format!(
            "the watch ends, as its caller closed its sending side of the connection, and a watch needs the \
             connection open both ways while it lasts; {}",
            sent(last)
        ),
        "keep the connection open both ways while the watch lasts, and watch again from the last `seq` read, with \
         `canvas watch --since <seq>`",
    )
}

/// A count with its thousands set apart by commas, as the protocol page writes it.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut written = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            written.push(',');
        }
        written.push(digit);
    }
    written
}

/// Reads a watch's connection until the client's end closes, or the watch's own thread closes it. Reading to its end
/// marks the watch closed by its client, and a read that fails marks its reader gone; either way the app is woken, and
/// drops the watch in that frame. A watch its own connection ended is left alone. A client sends nothing after its
/// call; whatever it sends is passed over.
///
/// A client that closes only its sending side, and one that closes the whole connection, read alike here, and the
/// second must be noticed at once: so both end the watch, and the first hears why in the watch's last line.
fn notice_gone(mut reading: &UnixStream, marks: &Marks) {
    let mut passed_over = [0_u8; 256];
    let closed = loop {
        match reading.read(&mut passed_over) {
            Ok(0) => break true,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break false,
        }
    };
    if marks.state.has_ended() {
        return;
    }
    if closed {
        marks.client_closed();
    } else {
        marks.reader_gone();
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead as _;

    use symbios_canvas_protocol::{Id, PROTOCOL_VERSION, Request};

    use super::*;
    use crate::control::tests::TestDir;

    /// A listener on a socket of its own, whose calls come out of the returned receiver, as the app would see them.
    fn listening(dir: &TestDir) -> (std::path::PathBuf, mpsc::Receiver<Envelope>) {
        let (path, inbox, _connections) = counted_listening(dir);
        (path, inbox)
    }

    /// [`listening`], with the count of the connections it serves.
    fn counted_listening(
        dir: &TestDir,
    ) -> (std::path::PathBuf, mpsc::Receiver<Envelope>, Connections) {
        let (path, inbox, connections, _wakes) = waking_listening(dir);
        // The waker's receiver is dropped: waking then fails quietly, as it does once the app's loop has ended.
        (path, inbox, connections)
    }

    /// [`counted_listening`], with the receiver of the wakes the connections send the app.
    fn waking_listening(
        dir: &TestDir,
    ) -> (
        std::path::PathBuf,
        mpsc::Receiver<Envelope>,
        Connections,
        mpsc::Receiver<()>,
    ) {
        let path = dir.join("c.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (calls, inbox) = mpsc::channel();
        let (wake, wakes) = mpsc::channel();
        let connections = Connections::default();
        let counted = connections.clone();
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        thread::spawn(move || accept(listener, calls, Waker::Headless(wake), counted, store));
        (path, inbox, connections, wakes)
    }

    #[test]
    fn a_put_reaches_the_app_with_its_content_kept_and_one_the_canvas_cannot_take_does_not() {
        let dir = TestDir::new("conn-put");
        let (path, inbox) = listening(&dir);
        let put = |session: &str, content: &str| {
            format!(
                "{{\"protocol\": {PROTOCOL_VERSION}, {session}\"request\": {{\"command\": \"item_put\", \"board\": \
                 \"plan\", \"item\": {{\"id\": \"note\", \"content\": {content}}}}}}}\n"
            )
        };
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let kept = envelope.kept.clone();
            envelope.reply.send(Answer::done(())).unwrap();
            (kept, inbox)
        });

        let kept = call(
            &path,
            &put(
                "\"session\": \"s1\", ",
                r#"{"kind": "text", "text": "the plan"}"#,
            ),
        );
        let (held, inbox) = app.join().unwrap();
        let without_session = call(&path, &put("", r#"{"kind": "text", "text": "elsewhere"}"#));
        let broken = call(
            &path,
            &put(
                "\"session\": \"s1\", ",
                r#"{"kind": "image", "image": "iVBORw0KGgoAAAANSUhEUg=="}"#,
            ),
        );

        assert!(kept.is_ok());
        let Some(Kept::Item(held)) = held else {
            panic!("the put came without its item kept: {held:?}")
        };
        let symbios_canvas_protocol::HeldContent::Text { hash, size } = held.content else {
            panic!("{held:?}")
        };
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        assert_eq!((store.get(&hash).unwrap(), size), (b"the plan".to_vec(), 8));
        assert!(
            inbox.try_recv().is_err(),
            "the refused puts did not reach the app"
        );
        assert_eq!(code(&without_session), Code::SessionRequired);
        assert_eq!(code(&broken), Code::BadContent);
        assert_eq!(store.held(), 8, "neither refused put kept anything");
    }

    #[test]
    fn the_answer_to_a_change_says_what_its_items_leave_out_when_the_change_changed_the_board() {
        use serde_json::json;
        use symbios_canvas_protocol::{Cell, Content, Item};

        let dir = TestDir::new("conn-cut");
        let (path, inbox) = listening(&dir);
        // The app answers each call in turn: a patch that changed its board, an `item_put`, which has no `changed` to
        // say, a patch that changed nothing, and one it refuses.
        let app = thread::spawn(move || {
            let patched =
                |changed: bool| json!({"board": "data", "revision": 2, "changed": changed});
            let written = json!({"board": "data", "item": "tall", "revision": 3, "replaced": true});
            for answer in [
                Answer::done(patched(true)),
                Answer::done(written),
                Answer::done(patched(false)),
                Answer::from(Failure::new(
                    Code::NoSuchBoard,
                    "no board `data`",
                    "make it",
                )),
            ] {
                inbox.recv().unwrap().reply.send(answer).unwrap();
            }
        });
        let id = |name: &str| Id::new(name).unwrap();
        let item = |name: &str, content: Content| Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(name),
            title: None,
            caption: None,
            content,
        };
        let table = |name: &str, rows: usize| {
            item(
                name,
                Content::Table {
                    columns: vec!["built".to_owned()],
                    rows: (0..rows).map(|_| vec![Cell::Bool(true)]).collect(),
                },
            )
        };
        let text = |name: &str, chars: usize| {
            item(
                name,
                Content::Text {
                    text: "x".repeat(chars),
                },
            )
        };
        let line = |request: Request| {
            let call = Call::new(Some(id("s1")), request);
            format!("{}\n", serde_json::to_string(&call).unwrap())
        };
        let patch = |changes: Vec<Change>| {
            line(Request::BoardPatch {
                board: id("data"),
                changes,
                show: false,
                transient: false,
            })
        };
        // What a patch says last of an item counts: `twice` is put long and then short, `gone` put and removed.
        let changes = || {
            vec![
                Change::Put(table("tall", 10_000)),
                Change::Put(text("note", 12)),
                Change::Put(text("log", 100_004)),
                Change::Put(table("twice", 501)),
                Change::Put(table("twice", 500)),
                Change::Put(table("gone", 9_000)),
                Change::Remove(id("gone")),
            ]
        };

        let patched = call(&path, &patch(changes()));
        let put = call(
            &path,
            &line(Request::ItemPut {
                board: id("data"),
                item: table("tall", 10_000),
                transient: false,
            }),
        );
        let unchanged = call(&path, &patch(changes()));
        let refused = call(&path, &patch(changes()));
        app.join().unwrap();

        let Answer::Done(patched) = patched else {
            panic!("{patched:?}")
        };
        assert_eq!(
            patched,
            json!({"board": "data", "revision": 2, "changed": true, "cut": [
                {"item": "tall", "rows": [500, 10000]},
                {"item": "log", "chars": 100000, "more_bytes": 4},
            ]})
        );
        let Answer::Done(put) = put else {
            panic!("{put:?}")
        };
        assert_eq!(put["cut"], json!([{"item": "tall", "rows": [500, 10000]}]));
        assert_eq!(
            unchanged,
            Answer::done(json!({"board": "data", "revision": 2, "changed": false})),
            "a change that changed nothing put nothing to say it of"
        );
        assert_eq!(code(&refused), Code::NoSuchBoard);
    }

    #[test]
    fn a_document_reaches_the_app_with_its_items_kept_and_one_with_problems_does_not() {
        use symbios_canvas_protocol::{Content, Id, Item};

        let dir = TestDir::new("conn-apply");
        let (path, inbox) = listening(&dir);
        let in_store = |store: &std::path::Path| {
            let mut names: Vec<String> = std::fs::read_dir(store)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let store = dir.join("store");
        let seen = store.clone();
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let kept = envelope.kept.clone();
            // What the app is handed is in the store by now (canvas #83).
            let there = in_store(&seen);
            envelope.reply.send(Answer::done(())).unwrap();
            (kept, there, inbox)
        });
        let text = |name: &str| Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new(name).unwrap(),
            title: None,
            caption: None,
            content: Content::Text {
                text: format!("about {name}"),
            },
        };
        let apply = |items: Vec<Item>, session: Option<&str>| {
            let request = Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                board: Id::new("plan").unwrap(),
                title: None,
                items,
                layout: None,
                state: Default::default(),
                show: false,
                reset_state: false,
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                transient: false,
            };
            let call = Call::new(session.map(|name| Id::new(name).unwrap()), request);
            format!("{}\n", serde_json::to_string(&call).unwrap())
        };

        let applied = call(&path, &apply(vec![text("a"), text("b")], Some("s1")));
        let (kept, there, inbox) = app.join().unwrap();
        let refused = call(&path, &apply(vec![text("z"), text("z")], Some("s1")));
        let without_session = call(&path, &apply(vec![text("c")], None));

        assert!(applied.is_ok());
        let Some(Kept::Items(held)) = kept else {
            panic!("the document came without its items kept: {kept:?}")
        };
        let ids: Vec<&str> = held.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        let Answer::Failed(failure) = refused else {
            panic!("{refused:?}")
        };
        assert_eq!(failure.code, Code::BadDocument);
        assert_eq!(failure.problems[0].at, "items[1]");
        assert_eq!(code(&without_session), Code::SessionRequired);
        assert!(
            inbox.try_recv().is_err(),
            "neither refused document reached the app"
        );
        assert_eq!(there.len(), 2, "{there:?}");
        assert!(
            there.iter().all(|name| crate::store::is_content_hash(name)),
            "both contents were under their names as the app was handed the document: {there:?}"
        );
        assert_eq!(
            in_store(&store),
            there,
            "a refused document leaves neither a content nor a file being written"
        );
    }

    #[test]
    fn a_content_is_kept_and_looked_for_without_the_app_and_an_item_names_it_by_its_hash() {
        let dir = TestDir::new("conn-content");
        let (path, inbox) = listening(&dir);
        let line = |request: Request, session: Option<&str>| {
            let call = Call::new(
                session.map(|name| symbios_canvas_protocol::Id::new(name).unwrap()),
                request,
            );
            format!("{}\n", serde_json::to_string(&call).unwrap())
        };
        let bytes = symbios_canvas_protocol::Bytes(b"the plan".to_vec());
        let hash = symbios_canvas_protocol::ContentHash::of(b"the plan");
        let never = symbios_canvas_protocol::ContentHash::of(b"never put");

        let before = call(
            &path,
            &line(
                Request::ContentHas {
                    hashes: vec![hash.clone(), never.clone()],
                },
                None,
            ),
        );
        let kept = call(&path, &line(Request::ContentPut { bytes }, None));
        let after = call(
            &path,
            &line(
                Request::ContentHas {
                    hashes: vec![never.clone(), hash.clone(), never.clone()],
                },
                Some("s1"),
            ),
        );
        let too_large = call(
            &path,
            &line(
                Request::ContentPut {
                    bytes: symbios_canvas_protocol::Bytes(vec![0; MAX_CONTENT_BYTES + 1]),
                },
                None,
            ),
        );
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let kept = envelope.kept.clone();
            envelope.reply.send(Answer::done(())).unwrap();
            (kept, inbox)
        });
        let item = symbios_canvas_protocol::Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: symbios_canvas_protocol::Id::new("note").unwrap(),
            title: None,
            caption: None,
            content: symbios_canvas_protocol::Content::Stored {
                kind: symbios_canvas_protocol::Kind::Text,
                hash: hash.clone(),
                alt: None,
            },
        };
        let put = call(
            &path,
            &line(
                Request::ItemPut {
                    board: symbios_canvas_protocol::Id::new("plan").unwrap(),
                    item: item.clone(),
                    transient: false,
                },
                Some("s1"),
            ),
        );
        let (held, inbox) = app.join().unwrap();
        let lacking_item = symbios_canvas_protocol::Item {
            mark: false,
            marks: Vec::new(),
            content: symbios_canvas_protocol::Content::Stored {
                kind: symbios_canvas_protocol::Kind::Text,
                hash: never.clone(),
                alt: None,
            },
            ..item
        };
        let refused = call(
            &path,
            &line(
                Request::ItemPut {
                    board: symbios_canvas_protocol::Id::new("plan").unwrap(),
                    item: lacking_item,
                    transient: false,
                },
                Some("s1"),
            ),
        );

        assert_eq!(
            before,
            Answer::done(ContentLacking {
                lacking: vec![hash.clone(), never.clone()]
            })
        );
        assert_eq!(
            kept,
            Answer::done(ContentKept {
                hash: hash.clone(),
                size: 8
            })
        );
        assert_eq!(
            after,
            Answer::done(ContentLacking {
                lacking: vec![never.clone()]
            }),
            "each once, with or without a session"
        );
        assert_eq!(code(&too_large), Code::TooLarge);
        assert!(put.is_ok());
        let Some(Kept::Item(held)) = held else {
            panic!("the put came without its item kept: {held:?}")
        };
        assert_eq!(
            held.content,
            symbios_canvas_protocol::HeldContent::Text {
                hash: hash.to_string(),
                size: 8
            }
        );
        assert_eq!(code(&refused), Code::NoSuchContent);
        assert!(
            inbox.try_recv().is_err(),
            "the content calls and the refused put never reached the app"
        );
    }

    #[test]
    fn a_content_past_one_calls_cap_is_put_in_two_parts_without_the_app_and_then_found() {
        let dir = TestDir::new("conn-parts");
        let (path, inbox) = listening(&dir);
        let line = |request: Request| {
            format!(
                "{}\n",
                serde_json::to_string(&Call::new(None, request)).unwrap()
            )
        };
        // 20 MiB, past what one call carries: a part of 16 MiB and one of 4.
        let whole: Vec<u8> = (0..20 * 1024 * 1024_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        let hash = symbios_canvas_protocol::ContentHash::of(&whole);
        let size = whole.len() as u64;
        let part = |offset: usize, end: usize| Request::ContentPart {
            hash: hash.clone(),
            size,
            offset: offset as u64,
            bytes: symbios_canvas_protocol::Bytes(whole[offset..end].to_vec()),
        };
        let has = || {
            call(
                &path,
                &line(Request::ContentHas {
                    hashes: vec![hash.clone()],
                }),
            )
        };

        let first = call(&path, &line(part(0, MAX_CONTENT_BYTES)));
        let between = has();
        let last = call(&path, &line(part(MAX_CONTENT_BYTES, whole.len())));
        let after = has();

        let kept = |received: u64| {
            Answer::done(ContentPartKept {
                hash: hash.clone(),
                size,
                received,
            })
        };
        assert_eq!(first, kept(MAX_CONTENT_BYTES as u64));
        assert_eq!(
            between,
            Answer::done(ContentLacking {
                lacking: vec![hash.clone()]
            }),
            "not in the store until its last part"
        );
        assert_eq!(last, kept(size));
        assert_eq!(after, Answer::done(ContentLacking { lacking: vec![] }));

        // And read back as it was put (canvas #81): a part of 16 MiB from its start, and the rest from there.
        let get = |hash: &symbios_canvas_protocol::ContentHash, offset: Option<u64>| {
            call(
                &path,
                &line(Request::ContentGet {
                    hash: hash.clone(),
                    offset,
                }),
            )
        };
        let read = |answer: Answer| -> ContentRead {
            let Answer::Done(result) = answer else {
                panic!("{answer:?}")
            };
            serde_json::from_value(result).unwrap()
        };
        let start = read(get(&hash, None));
        let rest = read(get(&hash, Some(MAX_CONTENT_BYTES as u64)));
        let end = read(get(&hash, Some(size)));
        assert_eq!((start.size, start.offset), (size, 0));
        assert!(start.bytes.as_slice() == &whole[..MAX_CONTENT_BYTES]);
        assert_eq!((rest.size, rest.offset), (size, MAX_CONTENT_BYTES as u64));
        assert!(rest.bytes.as_slice() == &whole[MAX_CONTENT_BYTES..]);
        assert_eq!((end.size, end.bytes.len()), (size, 0));
        assert_eq!(code(&get(&hash, Some(size + 1))), Code::BadRequest);
        let never = symbios_canvas_protocol::ContentHash::of(b"never put");
        assert_eq!(code(&get(&never, None)), Code::NoSuchContent);
        assert!(inbox.try_recv().is_err(), "the parts never reached the app");
    }

    fn call(path: &std::path::Path, line: &str) -> Answer {
        let mut stream = UnixStream::connect(path).unwrap();
        // INTENTIONAL: a canvas that refuses a long line may hang up before the last of it is sent.
        let _ = stream.write_all(line.as_bytes());
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    fn code(answer: &Answer) -> Code {
        match answer {
            Answer::Failed(failure) => failure.code,
            Answer::Done(result) => panic!("done: {result}"),
        }
    }

    #[test]
    fn a_call_reaches_the_app_and_its_answer_comes_back_on_the_same_connection() {
        let dir = TestDir::new("conn-call");
        let (path, inbox) = listening(&dir);
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            assert_eq!(envelope.call.request, Request::Status);
            envelope
                .reply
                .send(Answer::done(serde_json::json!({"here": true})))
                .unwrap();
        });

        let answer = call(
            &path,
            &format!(
                "{{\"protocol\": {PROTOCOL_VERSION}, \"request\": {{\"command\": \"status\"}}}}\n"
            ),
        );

        assert_eq!(answer, Answer::done(serde_json::json!({"here": true})));
        app.join().unwrap();
    }

    #[test]
    fn a_call_that_does_not_read_is_refused_without_the_app() {
        let dir = TestDir::new("conn-bad");
        let (path, inbox) = listening(&dir);

        assert_eq!(code(&call(&path, "not json\n")), Code::BadRequest);
        assert_eq!(
            code(&call(
                &path,
                "{\"protocol\": 9, \"request\": {\"command\": \"board_list\"}}\n"
            )),
            Code::ProtocolMismatch
        );
        assert!(inbox.try_recv().is_err(), "nothing reached the app");
    }

    #[test]
    fn a_line_past_the_cap_is_refused_for_its_length_where_reading_passes_it() {
        let dir = TestDir::new("conn-long");
        let (path, inbox) = listening(&dir);
        let line = "x".repeat(MAX_LINE_BYTES + 4096);

        let answer = call(&path, &line);

        assert_eq!(code(&answer), Code::TooLarge);
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn a_connection_that_ends_without_a_word_gets_no_answer() {
        let dir = TestDir::new("conn-probe");
        let (path, _inbox) = listening(&dir);
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();

        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).unwrap();

        assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
    }

    #[test]
    fn settling_waits_for_an_answer_on_its_way_and_no_longer_than_it_is_given() {
        let dir = TestDir::new("conn-settle");
        let (path, inbox, connections) = counted_listening(&dir);
        let client = thread::spawn(move || {
            call(
                &path,
                &format!(
                    "{{\"protocol\": {PROTOCOL_VERSION}, \"request\": {{\"command\": \"status\"}}}}\n"
                ),
            )
        });
        // The call has reached the app, and its answer is still to come.
        let envelope = inbox.recv().unwrap();

        let while_waiting = connections.settle(Duration::from_millis(50));
        // The app ends with the call unanswered; the connection says so, and is served.
        drop(envelope);
        let once_answered = connections.settle(Duration::from_secs(10));

        assert!(!while_waiting, "an answer on its way is waited for");
        assert!(once_answered);
        assert_eq!(code(&client.join().unwrap()), Code::NotRunning);
    }

    /// An `events` call line from session `s1`.
    fn events_line(since: u64, wait_secs: u32) -> String {
        let call = Call::new(
            Some(symbios_canvas_protocol::Id::new("s1").unwrap()),
            Request::Events {
                since,
                wait_secs,
                peek: false,
                until: None,
            },
        );
        format!("{}\n", serde_json::to_string(&call).unwrap())
    }

    #[test]
    fn a_waiting_call_that_sees_no_event_is_answered_with_the_empty_page_at_its_deadline() {
        let dir = TestDir::new("conn-wait");
        let (path, inbox) = listening(&dir);
        // The app, as it finds no event: it leaves the empty page and keeps the reply, which no event answers.
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let wait = envelope
                .wait
                .clone()
                .expect("a call that waits says until when");
            wait.empty
                .set(Answer::done(
                    serde_json::json!({"events": [], "next": 4, "dropped": 0}),
                ))
                .unwrap();
            // Kept past the deadline, as the log keeps a waiting call until it next touches the session's calls.
            thread::sleep(Duration::from_millis(1_500));
            drop(envelope.reply);
            (wait.until, inbox)
        });
        let asked = Instant::now();

        let answer = call(&path, &events_line(4, 1));
        let answered = asked.elapsed();
        let (until, inbox) = app.join().unwrap();

        assert_eq!(
            answer,
            Answer::done(serde_json::json!({"events": [], "next": 4, "dropped": 0}))
        );
        assert!(
            answered >= Duration::from_millis(950) && answered < Duration::from_millis(1_400),
            "answered after {answered:?}, by the connection at the deadline, not by the app"
        );
        assert!(until <= asked + Duration::from_secs(1) + Duration::from_millis(50));
        // A call that asks not to wait carries no wait, and is answered by the app at once.
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let waits = envelope.wait.is_some();
            envelope.reply.send(Answer::done(())).unwrap();
            waits
        });
        assert!(call(&path, &events_line(4, 0)).is_ok());
        assert!(!app.join().unwrap());
    }

    #[test]
    fn a_page_is_given_once_its_connection_wrote_it_and_a_peek_or_a_refusal_gives_none() {
        let dir = TestDir::new("conn-written");
        let (path, inbox, connections, wakes) = waking_listening(&dir);
        let page = serde_json::json!({"events": [{"seq": 4}, {"seq": 5}], "next": 5, "dropped": 0});
        let answers = [
            Answer::done(page.clone()),
            Answer::done(page.clone()),
            Failure::new(Code::Internal, "no", "h").into(),
        ];
        let app = thread::spawn(move || {
            for answer in answers {
                let envelope = inbox.recv().unwrap();
                envelope.reply.send(answer).unwrap();
            }
        });
        let line = |peek: bool| {
            let call = Call::new(
                Some(Id::new("s1").unwrap()),
                Request::Events {
                    since: 3,
                    wait_secs: 0,
                    peek,
                    until: None,
                },
            );
            format!("{}\n", serde_json::to_string(&call).unwrap())
        };
        let before = connections.take_written();

        let read = call(&path, &line(false));
        let peeked = call(&path, &line(true));
        let refused = call(&path, &line(false));
        app.join().unwrap();
        assert!(connections.settle(Duration::from_secs(5)));
        let woken = wakes.try_iter().count();

        assert!(before.is_empty(), "nothing before a page is written");
        assert!(read.is_ok() && peeked.is_ok() && !refused.is_ok());
        let s1 = Id::new("s1").unwrap();
        assert_eq!(
            connections.take_written(),
            [
                Written {
                    session: s1.clone(),
                    events: Some((4, 5))
                },
                Written {
                    session: s1,
                    events: None
                }
            ],
            "the page's events from its first to its last; a peek's none; a refusal is not told"
        );
        assert!(
            woken >= 5,
            "each call wakes the app, and each page written: {woken}"
        );
    }

    #[test]
    fn a_waiting_call_whose_client_closes_is_marked_and_one_that_closes_its_sending_side_still_reads_its_page()
     {
        let dir = TestDir::new("conn-wait-gone");
        let (path, inbox, connections, wakes) = waking_listening(&dir);
        let page = serde_json::json!({"events": [{"seq": 4}], "next": 4, "dropped": 0});
        let closing = UnixStream::connect(&path).unwrap();
        (&closing).write_all(events_line(0, 60).as_bytes()).unwrap();
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        let closed = inbox.recv().unwrap();
        let caller = closed.wait.as_ref().unwrap().caller.clone();
        let before = caller.is_gone();

        drop(closing);
        let woken = wakes.recv_timeout(Duration::from_secs(10));
        let marked = (caller.is_gone(), connections.take_callers_gone());
        // The app still answers it, at its session's next event: nobody reads that, and the write that fails gives
        // nothing.
        closed.reply.send(Answer::done(page.clone())).unwrap();

        let mut half = UnixStream::connect(&path).unwrap();
        half.write_all(events_line(0, 60).as_bytes()).unwrap();
        half.shutdown(Shutdown::Write).unwrap();
        let envelope = inbox.recv().unwrap();
        let half_caller = envelope.wait.as_ref().unwrap().caller.clone();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !half_caller.is_gone() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        envelope.reply.send(Answer::done(page)).unwrap();
        let mut answer = String::new();
        BufReader::new(&half).read_line(&mut answer).unwrap();
        let heard: Answer = serde_json::from_str(&answer).unwrap();

        assert!(!before, "a call waiting is not gone");
        assert!(woken.is_ok(), "the connection woke the app");
        assert_eq!(marked, (true, true));
        assert!(
            half_caller.is_gone(),
            "a closed sending side is noticed too"
        );
        assert!(
            heard.is_ok(),
            "a client that closed only its sending side still reads its page: {answer}"
        );
        assert!(
            connections.settle(Duration::from_secs(5)),
            "the threads end with the call"
        );
        assert_eq!(
            connections.take_written(),
            [Written {
                session: symbios_canvas_protocol::Id::new("s1").unwrap(),
                events: Some((4, 4))
            }],
            "only the page written to the client that reads gives its events"
        );
    }

    #[test]
    fn a_waiting_call_the_app_takes_only_after_its_deadline_is_answered_the_empty_page_it_leaves() {
        let dir = TestDir::new("conn-wait-late");
        let (path, inbox) = listening(&dir);
        // The app, held up past the call's deadline by a long frame: it leaves the empty page and keeps no reply.
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            let wait = envelope.wait.clone().unwrap();
            thread::sleep(
                wait.until.saturating_duration_since(Instant::now()) + Duration::from_millis(200),
            );
            wait.empty
                .set(Answer::done(
                    serde_json::json!({"events": [], "next": 0, "dropped": 0}),
                ))
                .unwrap();
            drop(envelope);
        });

        let answer = call(&path, &events_line(0, 1));

        app.join().unwrap();
        assert_eq!(
            answer,
            Answer::done(serde_json::json!({"events": [], "next": 0, "dropped": 0}))
        );
    }

    #[test]
    fn a_waiting_call_the_app_drops_before_its_deadline_says_the_canvas_stopped() {
        let dir = TestDir::new("conn-wait-stop");
        let (path, inbox) = listening(&dir);
        let app = thread::spawn(move || {
            let envelope = inbox.recv().unwrap();
            envelope
                .wait
                .as_ref()
                .unwrap()
                .empty
                .set(Answer::done(()))
                .unwrap();
            // The app ends with the call still waiting.
            drop(envelope);
        });

        let answer = call(&path, &events_line(0, 100));

        app.join().unwrap();
        assert_eq!(code(&answer), Code::NotRunning);
    }

    /// A `watch` call line from session `s1`.
    fn watch_line(since: u64) -> String {
        let call = Call::new(Some(Id::new("s1").unwrap()), Request::Watch { since });
        format!("{}\n", serde_json::to_string(&call).unwrap())
    }

    /// The app, as far as a watch needs it: it takes the watch that comes, answers it from a log of its own, and
    /// hands back the log, to append to.
    fn watched(inbox: &mpsc::Receiver<Envelope>, log: &mut crate::events::EventLog) {
        let envelope = inbox.recv().unwrap();
        let Request::Watch { since } = envelope.call.request else {
            panic!("not a watch: {:?}", envelope.call.request);
        };
        let watch = envelope.watch.expect("a watch comes with its channel");
        let watching = log.watch(&Id::new("s1").unwrap(), since, watch).unwrap();
        envelope.reply.send(Answer::done(watching)).unwrap();
    }

    /// A press of `item` on session `s1`'s board, with a label `bytes` long.
    fn press(log: &mut crate::events::EventLog, item: &str, bytes: usize) -> u64 {
        log.press(
            crate::boards::Source::StandIn,
            &Id::new("s1").unwrap(),
            &Id::new("song").unwrap(),
            &Id::new(item).unwrap(),
            &"x".repeat(bytes),
        )
    }

    /// Reads one line of `reader`, as JSON; `None` at the end of the connection.
    fn next_line(reader: &mut BufReader<UnixStream>) -> Option<serde_json::Value> {
        let mut line = String::new();
        let read = reader.read_line(&mut line).unwrap();
        (read > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    #[test]
    fn a_watch_is_answered_then_sent_each_event_as_a_line_and_ends_with_no_line_more_when_the_canvas_ends()
     {
        let dir = TestDir::new("conn-watch");
        let (path, inbox, connections) = counted_listening(&dir);
        let mut log = crate::events::EventLog::default();
        press(&mut log, "one", 3);
        press(&mut log, "two", 3);
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(watch_line(1).as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());

        watched(&inbox, &mut log);
        let answer = next_line(&mut reader);
        let kept = next_line(&mut reader);
        press(&mut log, "three", 3);
        let new = next_line(&mut reader);
        // The canvas ends: the log goes, and with it the watch.
        drop(log);
        let after = next_line(&mut reader);

        assert_eq!(
            answer,
            Some(serde_json::json!({"ok": true, "result": {"since": 1, "dropped": 0}}))
        );
        let kept = kept.unwrap();
        assert_eq!(
            (kept["seq"].clone(), kept["kind"].clone()),
            (serde_json::json!(2), serde_json::json!("press"))
        );
        assert_eq!(kept["payload"]["item"], "two");
        assert_eq!(new.unwrap()["seq"], 3);
        assert_eq!(after, None, "no line more");
        assert!(
            connections.settle(Duration::from_secs(5)),
            "the connection was served"
        );
    }

    #[test]
    fn a_watch_whose_reader_stops_reading_falls_behind_without_holding_up_the_app_and_says_so_last()
    {
        let dir = TestDir::new("conn-behind");
        let (path, inbox, connections) = counted_listening(&dir);
        let mut log = crate::events::EventLog::default();
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(watch_line(0).as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        watched(&inbox, &mut log);
        let answer = next_line(&mut reader);

        // The reader reads nothing more while the app appends: what the socket cannot take, the app holds, up to the
        // cap, and then lets go of the watch. No append waits for the connection.
        let total = 3 * MAX_WATCH_QUEUE;
        let mut slowest = Duration::ZERO;
        for _ in 0..total {
            let started = Instant::now();
            press(&mut log, "play", 2_000);
            slowest = slowest.max(started.elapsed());
        }
        // What the connection wrote while its reader stalled, and the app handed it: only the first is given.
        thread::sleep(Duration::from_millis(100));
        log.hear_watches();
        let given_while_stalled = log.listening_all()[0].read;
        let mut seqs = Vec::new();
        let last = loop {
            let line = next_line(&mut reader).expect("a last line");
            match line["seq"].as_u64() {
                Some(seq) => seqs.push(seq),
                None => break line,
            }
        };
        let after = next_line(&mut reader);

        assert_eq!(answer.unwrap()["ok"], true);
        assert!(
            slowest < Duration::from_millis(500),
            "an append waited {slowest:?}"
        );
        let sent = seqs.len();
        assert!(
            seqs.iter().zip(1..).all(|(seq, want)| *seq == want),
            "in order, none missed"
        );
        assert!(
            sent > MAX_WATCH_QUEUE && sent < total,
            "{sent}: what the socket took and the app held"
        );
        let failure: Failure = serde_json::from_value(last["error"].clone()).unwrap();
        assert_eq!(last["ok"], false);
        assert_eq!(failure.code, Code::FellBehind);
        assert!(
            failure.message.contains("1,000 events")
                && failure
                    .message
                    .ends_with(&format!("the last event it sent was {sent}")),
            "{}",
            failure.message
        );
        assert!(
            failure.hint.contains("canvas watch --since <seq>"),
            "{}",
            failure.hint
        );
        assert_eq!(after, None, "and the connection closes");
        assert_eq!(log.watchers(), 0);
        assert!(connections.settle(Duration::from_secs(5)));
        assert!(
            given_while_stalled > 0
                && given_while_stalled + (MAX_WATCH_QUEUE as u64) / 2 < sent as u64,
            "lines held for the connection but not written are not given: {given_while_stalled} of {sent}"
        );
        log.hear_watches();
        assert_eq!(
            log.listening_all()[0].read,
            sent as u64,
            "and once written, they are"
        );
    }

    #[test]
    fn a_watchs_connection_keeps_no_timeout_either_way_from_its_answer_on() {
        let (stream, _other) = UnixStream::pair().unwrap();
        stream.set_read_timeout(Some(READ_WITHIN)).unwrap();
        stream.set_write_timeout(Some(READ_WITHIN)).unwrap();

        unlimited(&stream).unwrap();

        assert_eq!(stream.read_timeout().unwrap(), None);
        assert_eq!(stream.write_timeout().unwrap(), None);
    }

    #[test]
    fn a_watch_whose_caller_closes_its_sending_side_ends_with_a_last_line_that_says_why() {
        let dir = TestDir::new("conn-half");
        let (path, inbox, connections, wakes) = waking_listening(&dir);
        let mut log = crate::events::EventLog::default();
        press(&mut log, "one", 3);
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(watch_line(0).as_bytes()).unwrap();
        // As `socat` and many helpers do after their call.
        stream.shutdown(Shutdown::Write).unwrap();
        // A line that never comes fails the test rather than holding it up.
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());

        // The call's wake, then the app's answer.
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        watched(&inbox, &mut log);
        let answer = next_line(&mut reader);
        let kept = next_line(&mut reader);
        // The connection reads to the end, marks the watch and wakes the app, whose frame drops it. It wakes the app
        // as well once it has written the kept line (canvas #46), and the two come in either order: each wake is a
        // frame, until the one that drops it.
        let deadline = Instant::now() + Duration::from_secs(10);
        while log.open_watches() > 0 && Instant::now() < deadline {
            if wakes.recv_timeout(Duration::from_millis(500)).is_ok() {
                log.drop_gone();
            }
        }
        let open = log.open_watches();
        let last = next_line(&mut reader).expect("a last line");
        let after = next_line(&mut reader);

        assert_eq!(answer.unwrap()["ok"], true);
        assert_eq!(kept.unwrap()["seq"], 1);
        assert_eq!(open, 0, "no longer counted");
        let failure: Failure = serde_json::from_value(last["error"].clone()).unwrap();
        assert_eq!(last["ok"], false);
        assert_eq!(failure.code, Code::BadRequest);
        assert!(
            failure.message.contains("closed its sending side")
                && failure.message.contains("open both ways")
                && failure.message.ends_with("the last event it sent was 1"),
            "{}",
            failure.message
        );
        assert!(
            failure.hint.contains("keep the connection open")
                && failure.hint.contains("canvas watch --since <seq>"),
            "{}",
            failure.hint
        );
        assert_eq!(after, None, "and the connection closes");
        assert!(connections.settle(Duration::from_secs(5)));
    }

    #[test]
    fn a_watch_whose_client_closes_its_end_is_marked_gone_and_dropped_when_the_app_next_looks() {
        let dir = TestDir::new("conn-gone");
        let (path, inbox, connections) = counted_listening(&dir);
        let mut log = crate::events::EventLog::default();
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(watch_line(0).as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        watched(&inbox, &mut log);
        assert!(next_line(&mut reader).is_some());
        let open = log.watchers();

        drop(reader);
        drop(stream);
        // The connection's reading thread notices; the app looks when a status asks.
        let deadline = Instant::now() + Duration::from_secs(10);
        while log.watchers() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let after = log.watchers();

        assert_eq!((open, after), (1, 0));
        assert!(
            connections.settle(Duration::from_secs(5)),
            "the connection's thread ends with the watch the app let go of"
        );
    }

    #[test]
    fn a_call_the_app_drops_unanswered_says_the_canvas_stopped() {
        let dir = TestDir::new("conn-drop");
        let (path, inbox) = listening(&dir);
        // The app ending with the call still waiting: its reply goes with it.
        let app = thread::spawn(move || drop(inbox.recv().unwrap()));

        let answer = call(
            &path,
            &format!(
                "{{\"protocol\": {PROTOCOL_VERSION}, \"request\": {{\"command\": \"stop\"}}}}\n"
            ),
        );

        app.join().unwrap();
        assert_eq!(code(&answer), Code::NotRunning);
    }
}
