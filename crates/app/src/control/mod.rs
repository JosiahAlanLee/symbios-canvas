//! The control socket: how the `canvas` command line, the tests and later an MCP server reach the running canvas
//! (docs/protocol.md).
//!
//! A Unix socket that only its owner can open, at the path `symbios_canvas_protocol::socket_path` names, with a lock
//! beside it that makes this canvas the only one listening there ([`open`]). One thread accepts connections, and each
//! connection gets a thread that reads its one call, hands it to the app over a channel, wakes the app's loop, and
//! writes the answer back. The app answers in its next frame; an `events` call that finds no event waits for one, and
//! its connection's thread answers it with the empty page when its wait is over ([`Waiting`]), while a second thread
//! of the connection notices the client's end closing ([`CallState`]). A `watch` call's connection stays open after
//! its answer, and its thread writes each event of the session the app hands it, a line each, while a second thread
//! of the connection notices the client's end closing ([`Watch`]). The app sleeps until something happens
//! (docs/plan.md, "Quiet when idle"), so a call must wake it: through winit's event loop in the window, or through the
//! headless loop's channel without one ([`Waker`]).
//!
//! An event is given to the session's agent, and so read (canvas #46), only once its line was written to the agent's
//! connection: the connection tells the app what it wrote of an `events` answer ([`Written`]), and a watch's what it
//! wrote of its lines ([`WatchState`]). The socket's buffer is the limit of what the canvas can know.
//!
//! As the app ends, its socket's path goes in its last frame ([`withdraw`]), the answers still on their way go out
//! once its loop has ended ([`Connections::settle`]), and the lock goes last, as the hold drops.

mod answer;
mod connection;
mod socket;

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::window::ExitSystems;
use bevy::winit::{EventLoopProxy, EventLoopProxyWrapper, WinitUserEvent};
use symbios_canvas_protocol::{Answer, Call, Failure, HeldItem, Id, MAX_WATCH_QUEUE};

use crate::store::Store;

pub use socket::{LOCK_WAIT, open};

/// How long an ending canvas waits for the answers still on its way to go out, before it lets go of its socket.
pub const SETTLE_WITHIN: Duration = Duration::from_secs(1);

/// A call handed to the app, and where its answer goes.
pub struct Envelope {
    /// The call, as the socket read it.
    pub call: Call,
    /// What the socket's thread prepared for the call, for a call that puts items.
    pub kept: Option<Kept>,
    /// Where the app sends the answer.
    pub reply: mpsc::Sender<Answer>,
    /// For an `events` call that may wait for an event: until when, and where the app leaves the empty page.
    pub wait: Option<Waiting>,
    /// For a `watch` call: where the app sends the session's events once it has answered.
    pub watch: Option<Watch>,
}

/// How an `events` call waits for its session's next event. The app keeps no timer for it: when it finds no event, it
/// leaves the empty page here and keeps the call's reply, which the session's next event answers in its frame
/// ([`crate::events::EventLog::wait`]); at `until` the connection's thread answers the empty page itself, unless the
/// app has answered first. Meanwhile the connection notices its client's end closing, in `caller`.
#[derive(Debug, Clone)]
pub struct Waiting {
    /// When the wait is over.
    pub until: Instant,
    /// The answer for a wait that sees no event: the page the call would have had at once.
    pub empty: Arc<OnceLock<Answer>>,
    /// What the call's connection and the app tell each other about the call while it waits.
    pub caller: Arc<CallState>,
}

/// What the app and the connection of an `events` call that waits tell each other, with no lock (canvas #46): whether
/// the call's client has gone, as a thread of the connection that reads it noticed its end closing, and whether the
/// connection is done with the call, so that the end of reading its own shutdown brings is not taken for that. A
/// call whose client has gone no longer counts as waiting, nor as listening, from the frame the connection wakes the
/// app for ([`crate::events::EventLog::caller_left`]), and is still answered as before.
#[derive(Debug, Default)]
pub struct CallState {
    gone: AtomicBool,
    ended: AtomicBool,
}

impl CallState {
    /// Marks the call's client gone: reading its connection came to the end, or failed.
    pub fn client_gone(&self) {
        self.gone.store(true, Ordering::SeqCst);
    }

    /// Whether the call's client has gone.
    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// Marks the call done with by its connection, before the connection shuts down.
    pub fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
    }

    /// Whether the connection is done with the call.
    pub fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }
}

/// What the connection of an `events` call wrote of its answer, as it tells the app once the answer was written
/// (canvas #46): the session, and the numbers of the first and the last event of the page, given to the agent from
/// then on. A page that held none, and a peek's, give nothing, and still count as the session looking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The call's session.
    pub session: Id,
    /// The first and the last event of the page written; none for an empty page, and for a peek's.
    pub events: Option<(u64, u64)>,
}

/// How a `watch` call's connection follows its session's events. The app answers the call on its reply, hands over
/// the events after its `since` that the log keeps, in one message that the connection makes the lines of, and from
/// then on sends each new event of the session, in the frame it happens ([`crate::events::EventLog::watch`]); the
/// connection's thread writes each as it comes, blocked on its channel in between, so that a watch costs the app no
/// timer and no frame. The app never waits for the connection: it holds at most [`MAX_WATCH_QUEUE`] new events the
/// connection has not taken yet, and a watch that would need more has fallen behind and is ended ([`WatchState`]).
#[derive(Debug, Clone)]
pub struct Watch {
    /// Where the app sends the events.
    pub lines: mpsc::Sender<WatchLine>,
    /// What the app and the connection's threads tell each other about the watch.
    pub state: Arc<WatchState>,
}

/// What the app sends a watch's connection.
#[derive(Debug, PartialEq)]
pub enum WatchLine {
    /// The events the log kept after the watch's `since` as the watch began, oldest first, which the connection's
    /// thread makes into lines, so that none is made in a frame. They do not count towards [`MAX_WATCH_QUEUE`].
    Kept(crate::events::Backlog),
    /// A new event, which counts towards [`MAX_WATCH_QUEUE`] until the connection takes it.
    New {
        /// The event's number in its session's log.
        seq: u64,
        /// The event's JSON, as an `events` page holds it, without a line end: made once for every watch of the
        /// session.
        json: Arc<str>,
    },
}

/// What the app and a watch's connection tell each other, with no lock: how many new events the app sent that the
/// connection has not taken yet, whether its reader has gone or its client closed its sending side, whether it fell
/// behind, and whether the connection is ending it; and the lines the connection wrote (canvas #46): the number of the
/// first and of the newest, and the newest the app gave the agent, so that an event a watch carries is read only once
/// its line was written, not when it was handed to the connection.
#[derive(Debug, Default)]
pub struct WatchState {
    held: AtomicUsize,
    gone: AtomicBool,
    closed: AtomicBool,
    fell_behind: AtomicBool,
    ended: AtomicBool,
    first_written: AtomicU64,
    written: AtomicU64,
    given: AtomicU64,
}

impl WatchState {
    /// Counts in a new event the app is about to send, when the watch has room for it: whether it has. A watch that
    /// has none fell behind, which this marks, and the app lets go of it, so that its connection, once it has written
    /// the events it holds, writes the last line that says so.
    pub fn hold_one(&self) -> bool {
        // Only the app adds, so the count read here only falls before the add.
        if self.held.load(Ordering::SeqCst) >= MAX_WATCH_QUEUE {
            self.fell_behind.store(true, Ordering::SeqCst);
            return false;
        }
        self.held.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// Counts out a new event the connection has taken.
    pub fn took_one(&self) {
        self.held.fetch_sub(1, Ordering::SeqCst);
    }

    /// Marks the watch's reader gone: reading its connection failed, or a write to it did. The app drops the watch
    /// in the frame the connection wakes it for, or when it next looks at the watches.
    pub fn reader_gone(&self) {
        self.gone.store(true, Ordering::SeqCst);
    }

    /// Marks the watch closed by its client: reading its connection came to the end, as the client closed its
    /// sending side, or the whole connection, which the two cannot tell apart. The app drops it as one whose reader
    /// has gone, and the connection, once it has written the events it holds, writes a last line that says why, when
    /// the watch did not fall behind; to a client that closed the whole connection, that write fails, harmlessly.
    pub fn client_closed(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// Whether the watch's reader has gone, or its client closed its side: either way the app drops it.
    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst) || self.closed.load(Ordering::SeqCst)
    }

    /// Whether the watch's client closed its side of the connection.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Whether the watch fell behind.
    pub fn fell_behind(&self) -> bool {
        self.fell_behind.load(Ordering::SeqCst)
    }

    /// Marks the watch ended by its own connection, before the connection shuts down, so that the end of reading
    /// which that shutdown brings is not taken for the client closing.
    pub fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
    }

    /// Whether the connection ended the watch itself.
    pub fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Notes that the connection wrote the line of the event numbered `seq`, the newest it wrote.
    pub fn wrote(&self, seq: u64) {
        // INTENTIONAL: only the first line's number is kept; the later ones find it set.
        let _ = self
            .first_written
            .compare_exchange(0, seq, Ordering::SeqCst, Ordering::SeqCst);
        self.written.store(seq, Ordering::SeqCst);
    }

    /// The numbers of the events whose lines the connection wrote since the app last asked, the first and the last,
    /// which the app gives the agent as it asks; none when it wrote none. The lines a watch writes are its session's
    /// events from its first on, one after another, so the numbers between the two are those written. Only the app
    /// asks.
    pub fn newly_written(&self) -> Option<(u64, u64)> {
        let last = self.written.load(Ordering::SeqCst);
        let given = self.given.load(Ordering::SeqCst);
        if last <= given {
            return None;
        }
        self.given.store(last, Ordering::SeqCst);
        let first = self.first_written.load(Ordering::SeqCst);
        Some((if given == 0 { first } else { given + 1 }, last))
    }
}

/// Items as a board will hold them, which the socket's thread has checked and whose contents it has kept in the
/// store already, so that neither holds up a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Kept {
    /// For an `item_put`: its item, boxed, as an item with its live properties is far larger than the others.
    Item(Box<HeldItem>),
    /// For a `board_apply`: the document's items, in its order, which the document as a whole has been checked
    /// with.
    Items(Vec<HeldItem>),
    /// For a `board_patch`: what each change kept, in the patch's order ([`crate::items::keep_patch`]): for a put,
    /// its item, or the problem its item has; nothing for any other change. The board checks the rest.
    Changes(Vec<Result<Option<HeldItem>, Failure>>),
}

/// Wakes the app's loop once a call waits for it, or a content the app asked for has been read.
#[derive(Resource, Clone)]
pub enum Waker {
    /// The window's loop, winit's, which a user event wakes.
    Window(EventLoopProxy<WinitUserEvent>),
    /// The headless loop, which waits on the other end of this channel.
    Headless(mpsc::Sender<()>),
}

impl Waker {
    /// The waker of an app with a window, once its plugins have made winit's event loop.
    pub fn window(app: &App) -> Self {
        let proxy: &EventLoopProxy<WinitUserEvent> =
            app.world().resource::<EventLoopProxyWrapper>();
        Self::Window(proxy.clone())
    }

    /// Wakes the loop, which then runs a frame.
    pub fn wake(&self) {
        // INTENTIONAL: a loop that has ended answers no more calls, and the call's own wait says so.
        let _ = match self {
            Self::Window(proxy) => proxy.send_event(WinitUserEvent::WakeUp).is_ok(),
            Self::Headless(wakes) => wakes.send(()).is_ok(),
        };
    }
}

/// Serves `listener`, the socket at `socket`, for `app` from now on: the socket's threads hand over the calls, with
/// what a put brings kept in `store`, `waker` wakes the app, and the app answers them in its frames, before
/// `Update`, so that a frame shows what its calls changed. In the frame the app ends in, the socket's path goes
/// ([`withdraw`]).
///
/// The connections it returns are the ones the socket serves: once the app has run, [`Connections::settle`] lets
/// their answers go out.
pub fn serve(
    app: &mut App,
    socket: &Path,
    listener: UnixListener,
    waker: Waker,
    store: Store,
) -> Result<Connections, String> {
    let (calls, inbox) = mpsc::channel();
    let connections = Connections::default();
    let counted = connections.clone();
    app.insert_resource(answer::Inbox::new(inbox))
        .insert_resource(answer::Started(Instant::now()))
        .insert_resource(Socket(socket.to_owned()))
        .insert_resource(Watched(connections.clone()))
        .add_systems(PreUpdate, (hear_connections, answer::answer_calls).chain())
        .add_systems(Last, withdraw.after(ExitSystems));
    thread::Builder::new()
        .name("canvas-control".into())
        .spawn(move || connection::accept(listener, calls, waker, counted, store))
        .map(|_| connections)
        .map_err(|error| format!("starting the control socket's thread: {error}"))
}

/// The connections, as far as the app asks them what they wrote and whether a client went ([`hear_connections`]).
#[derive(Resource)]
struct Watched(Connections);

/// Takes in, before the frame's calls, what the connections told the app since the last frame (canvas #46): the
/// `events` answers they wrote, each given to its session's agent ([`crate::events::EventLog::written`]); the lines
/// the watches wrote, given so ([`crate::events::EventLog::hear_watches`]); and every watch whose reader has gone,
/// and every `events` call whose client has gone, of every session, dropped in the frame that a connection woke the
/// app for as it marked it so: a closed reader of a quiet session holds no thread and no file descriptor until the
/// session's next event. No timer, no polling: a frame in which nothing came costs a few atomic reads, and one for
/// each watch open.
fn hear_connections(watched: Res<Watched>, events: Option<ResMut<crate::events::EventLog>>) {
    let written = watched.0.take_written();
    let readers_gone = watched.0.take_readers_gone();
    let callers_gone = watched.0.take_callers_gone();
    let Some(mut events) = events else {
        return;
    };
    for written in &written {
        events.written(written);
    }
    if readers_gone {
        events.drop_gone();
    }
    if callers_gone {
        events.caller_left();
    }
    events.hear_watches();
}

/// The socket's path, which [`withdraw`] takes away.
#[derive(Resource)]
struct Socket(PathBuf);

/// Takes the socket's path away in the frame the app ends in, before the app is torn down, which takes a while with
/// a window: from then on a client finds no canvas there, as it will once this one has ended, and a canvas that
/// starts meanwhile waits for the lock rather than taking this one for a running one. A call already on its way
/// still gets its answer, or hears that the canvas stopped. The hold removes the path again as it drops, and finds
/// it gone. Every watch ends in that frame too, so that its connection is served before the canvas lets go of its
/// socket.
fn withdraw(
    mut exits: MessageReader<AppExit>,
    socket: Res<Socket>,
    events: Option<ResMut<crate::events::EventLog>>,
) {
    if exits.read().next().is_some() {
        // INTENTIONAL: best effort; the hold tries again as it drops.
        let _ = fs::remove_file(&socket.0);
        // Every watch ends with the canvas, with no line more: its connection writes what it holds, and closes.
        if let Some(mut events) = events {
            events.end_watches();
        }
    }
}

/// The connections the socket's threads serve, counted, so that an ending canvas can let their answers go out before
/// the process ends and takes the threads with it; whether a watch's reader, or the client of an `events` call that
/// waits, went since the app last asked; and what the connections of `events` calls wrote, for the app to take.
#[derive(Clone, Default)]
pub struct Connections(Arc<Count>);

struct Count {
    open: Mutex<usize>,
    served: Condvar,
    readers_gone: AtomicBool,
    callers_gone: AtomicBool,
    written: mpsc::Sender<Written>,
    taken: Mutex<mpsc::Receiver<Written>>,
}

impl Default for Count {
    fn default() -> Self {
        let (written, taken) = mpsc::channel();
        Self {
            open: Mutex::default(),
            served: Condvar::default(),
            readers_gone: AtomicBool::default(),
            callers_gone: AtomicBool::default(),
            written,
            taken: Mutex::new(taken),
        }
    }
}

impl Connections {
    /// Counts one connection in, until the returned [`Counted`] drops.
    fn count_in(&self) -> Counted {
        *self.0.open.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Counted(self.clone())
    }

    /// Notes that a watch's reader went, after its connection marked the watch so, for the app to drop it in the frame
    /// the connection wakes it for.
    fn reader_went(&self) {
        self.0.readers_gone.store(true, Ordering::SeqCst);
    }

    /// Whether a watch's reader went since the last time this was asked.
    fn take_readers_gone(&self) -> bool {
        self.0.readers_gone.swap(false, Ordering::SeqCst)
    }

    /// Notes that the client of an `events` call that waits went, after its connection marked the call so, for the
    /// app to drop it in the frame the connection wakes it for.
    fn caller_went(&self) {
        self.0.callers_gone.store(true, Ordering::SeqCst);
    }

    /// Whether the client of an `events` call that waits went since the last time this was asked.
    fn take_callers_gone(&self) -> bool {
        self.0.callers_gone.swap(false, Ordering::SeqCst)
    }

    /// Tells the app what the connection of an `events` call wrote of its answer.
    fn wrote(&self, written: Written) {
        // INTENTIONAL: the receiver lives as long as the connections; a send cannot fail while one is served.
        let _ = self.0.written.send(written);
    }

    /// What the connections of `events` calls wrote since the last time this was asked, oldest first.
    fn take_written(&self) -> Vec<Written> {
        self.0
            .taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect()
    }

    /// Waits until every connection counted in has been served, or `within` has passed; whether they all were.
    pub fn settle(&self, within: Duration) -> bool {
        let open = self.0.open.lock().unwrap_or_else(PoisonError::into_inner);
        let (open, _) = self
            .0
            .served
            .wait_timeout_while(open, within, |open| *open > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *open == 0
    }
}

/// One connection, counted in until it drops.
struct Counted(Connections);

impl Drop for Counted {
    fn drop(&mut self) {
        let count = &self.0.0;
        let mut open = count.open.lock().unwrap_or_else(PoisonError::into_inner);
        *open -= 1;
        if *open == 0 {
            count.served.notify_all();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use bevy::app::TaskPoolPlugin;
    use bevy::prelude::*;

    use super::{SETTLE_WITHIN, Waker, open, serve, socket};
    use crate::store::Store;

    #[test]
    fn an_ending_canvas_answers_no_new_call_and_a_canvas_started_meanwhile_waits_for_it() {
        let dir = TestDir::new("ending");
        let path = dir.join("c.sock");
        let (hold, listener) = open(&path, Duration::ZERO).unwrap();
        let mut app = App::new();
        app.add_plugins(TaskPoolPlugin::default());
        let (wake, _wakes) = mpsc::channel();
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let connections = serve(&mut app, &path, listener, Waker::Headless(wake), store).unwrap();
        app.update();
        let while_running = socket::answers(&path);

        // The frame the app ends in. The app is not torn down yet, and still holds the lock.
        app.world_mut().write_message(AppExit::Success);
        app.update();
        let while_ending = socket::answers(&path);
        let started_meanwhile = open(&path, Duration::ZERO).map(drop);

        drop(app);
        let settled = connections.settle(SETTLE_WITHIN);
        drop(hold);

        assert!(while_running, "a running canvas answers");
        assert!(!while_ending, "an ending canvas answers no new call");
        let refused = started_meanwhile.unwrap_err();
        assert!(
            refused.contains("may be stopping"),
            "taken for a running canvas: {refused}"
        );
        assert!(settled, "every connection was served");
        assert!(open(&path, Duration::ZERO).is_ok(), "once it has ended");
    }

    #[test]
    fn every_watch_ends_in_the_frame_the_canvas_ends_in_with_no_line_more() {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::os::unix::net::UnixStream;

        let dir = TestDir::new("ending-watch");
        let path = dir.join("c.sock");
        let (hold, listener) = open(&path, Duration::ZERO).unwrap();
        let mut app = App::new();
        app.add_plugins(TaskPoolPlugin::default())
            .init_resource::<crate::events::EventLog>();
        let (wake, wakes) = mpsc::channel();
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let connections = serve(&mut app, &path, listener, Waker::Headless(wake), store).unwrap();
        let call = symbios_canvas_protocol::Call::new(
            Some(symbios_canvas_protocol::Id::new("s1").unwrap()),
            symbios_canvas_protocol::Request::Watch { since: 0 },
        );
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", serde_json::to_string(&call).unwrap()).unwrap();
        // The call wakes the app, whose frame answers it.
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        app.update();
        let mut reader = BufReader::new(stream);
        let mut answer = String::new();
        reader.read_line(&mut answer).unwrap();
        let watching = app
            .world_mut()
            .resource_mut::<crate::events::EventLog>()
            .watchers();

        app.world_mut().write_message(AppExit::Success);
        app.update();
        // Still in the app's hands, not torn down yet: the watch has ended all the same.
        let mut rest = String::new();
        let read = reader.read_line(&mut rest).unwrap();
        drop(app);
        let settled = connections.settle(SETTLE_WITHIN);
        drop(hold);

        assert!(answer.starts_with(r#"{"ok":true"#), "{answer}");
        assert_eq!(watching, 1);
        assert_eq!(read, 0, "no line more: {rest}");
        assert!(settled);
    }

    #[test]
    fn a_watch_whose_client_closes_is_dropped_in_the_frame_its_wake_brings_with_no_event_and_no_status()
     {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::os::unix::net::UnixStream;

        let dir = TestDir::new("closed-watch");
        let path = dir.join("c.sock");
        let (hold, listener) = open(&path, Duration::ZERO).unwrap();
        let mut app = App::new();
        app.add_plugins(TaskPoolPlugin::default())
            .init_resource::<crate::events::EventLog>();
        let (wake, wakes) = mpsc::channel();
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let connections = serve(&mut app, &path, listener, Waker::Headless(wake), store).unwrap();
        let call = symbios_canvas_protocol::Call::new(
            Some(symbios_canvas_protocol::Id::new("s1").unwrap()),
            symbios_canvas_protocol::Request::Watch { since: 0 },
        );
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", serde_json::to_string(&call).unwrap()).unwrap();
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        app.update();
        let mut reader = BufReader::new(stream);
        let mut answer = String::new();
        reader.read_line(&mut answer).unwrap();
        let held = |app: &App| {
            app.world()
                .resource::<crate::events::EventLog>()
                .open_watches()
        };
        let before = held(&app);

        drop(reader);
        // The connection notices, marks the watch and wakes the app: no event comes, and nobody asks for a status.
        let woken = wakes.recv_timeout(Duration::from_secs(10));
        app.update();
        let after = held(&app);
        let served = connections.settle(Duration::from_secs(5));
        drop(app);
        drop(hold);

        assert!(answer.starts_with(r#"{"ok":true"#), "{answer}");
        assert!(woken.is_ok(), "the connection woke the app");
        assert_eq!(
            (before, after),
            (1, 0),
            "dropped in the frame the wake brought"
        );
        assert!(served, "the connection's threads ended with the watch");
    }

    /// A directory of its own for one test, short enough to hold a socket, removed when the test ends, passed or
    /// failed. It derefs to its path.
    pub(crate) struct TestDir(PathBuf);

    impl TestDir {
        /// `scs-<name>-<pid>` in the system's temporary directory, emptied first.
        pub(crate) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("scs-{name}-{}", std::process::id()));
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
            // INTENTIONAL: best effort; a directory a killed run leaves stays until the temporary directory is wiped.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
