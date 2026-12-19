//! The app's side of the socket: each frame answers the calls that the socket's threads handed over since the last,
//! but for an `events` call that finds no event and asks to wait, which its session's next event answers. A `watch`
//! is answered at once, and its session's events follow on its connection.

use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Instant;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use symbios_canvas_protocol::{
    Answer, BoardShown, Call, ChimeKind, Code, Failure, Id, NoteAdded, PROTOCOL_VERSION, Request,
    Said, Status, StoreStatus, WorkingSet, check_label, check_working, describe, search_words,
};

use super::{Envelope, Kept, Waiting, Watch};
use crate::boards::{Boards, Document, Source, no_such_board};
use crate::events::EventLog;
use crate::notes::Spot;
use crate::stand_in::{self, StandIn};
use crate::tabs::Tabs;

/// The calls waiting for the app, handed over by the socket's threads.
#[derive(Resource)]
pub struct Inbox(Mutex<mpsc::Receiver<Envelope>>);

impl Inbox {
    /// An inbox that `receiver`'s sender fills.
    pub fn new(receiver: mpsc::Receiver<Envelope>) -> Self {
        Self(Mutex::new(receiver))
    }

    /// Every call waiting, oldest first.
    fn take(&self) -> Vec<Envelope> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect()
    }
}

/// When the canvas started, for `status`.
#[derive(Resource)]
pub struct Started(pub Instant);

/// Answers every call waiting, in the order they came. A `snapshot` is taken over a few frames, and answered once its
/// picture is taken ([`crate::snapshot`]); it shows the board as this call's turn finds it. An `events` call that asks
/// to wait and finds no event is answered by its session's next event ([`answer_events`]). Once every call is
/// answered, the chime the calls asked for plays, one of them at most (canvas #31, [`crate::sound::Sounds::ring`]).
///
/// Exclusive, as later requests may need any part of the world; a frame with nothing waiting costs one `try_recv`.
pub fn answer_calls(world: &mut World) {
    for envelope in world.resource::<Inbox>().take() {
        if matches!(envelope.call.request, Request::Snapshot { .. }) {
            crate::snapshot::ask(world, &envelope.call, envelope.reply);
            continue;
        }
        if let Some(wait) = envelope.wait {
            answer_events(world, &envelope.call, wait, envelope.reply);
            continue;
        }
        if let Some(watch) = envelope.watch {
            answer_watch(world, &envelope.call, watch, &envelope.reply);
            continue;
        }
        let answer = answer(world, &envelope.call, envelope.kept);
        // INTENTIONAL: the client may have stopped waiting; there is nobody left to tell.
        let _ = envelope.reply.send(answer);
    }
    // Read first, so that a frame that asked for no chime leaves the boards unchanged.
    if world
        .get_resource::<Boards>()
        .is_some_and(|boards| boards.sounds.chimes.asked())
    {
        world.resource_mut::<Boards>().sounds.ring(Instant::now());
    }
}

/// Answers an `events` call that asks to wait, as `wait` says: with its page at once when there are events after its
/// `since`, when its wait is over already, or when its `until` is the newest event or older, so that no event can
/// come for its page; otherwise it leaves the empty page for the connection's thread, which answers it at the
/// deadline, and the session's next event answers it on `reply` in its frame ([`EventLog::wait`]). The empty page is
/// left before the deadline is looked at, so that a connection whose wait ends meanwhile finds it. A call whose
/// client went before the app took it waits too, and counts as waiting and listening no more
/// ([`EventLog::caller_left`]): a client that closed only its sending side, as `socat` does, reads its page.
fn answer_events(world: &mut World, call: &Call, wait: Waiting, reply: mpsc::Sender<Answer>) {
    let Request::Events {
        since, until: upto, ..
    } = call.request
    else {
        // INTENTIONAL: the client may have stopped waiting; there is nobody left to tell.
        let _ = reply.send(answer(world, call, None));
        return;
    };
    let page = call
        .require_session()
        .and_then(|session| Ok((session, event_log(world)?)));
    let (session, mut log) = match page {
        Ok(found) => found,
        Err(failure) => {
            // INTENTIONAL: as above.
            let _ = reply.send(failure.into());
            return;
        }
    };
    let page = log.page(session, since, upto);
    if page.events.is_empty() {
        // INTENTIONAL: the app is the only one to set it, once.
        let _ = wait.empty.set(Answer::done(&page));
        let more = upto.is_none_or(|upto| upto > log.newest(session));
        if more && Instant::now() < wait.until {
            log.wait(session, (since, upto), wait.until, reply, wait.caller);
            return;
        }
    }
    // INTENTIONAL: as above.
    let _ = reply.send(Answer::done(page));
}

/// Answers a `watch` call, and from then on its session's events follow on `watch` ([`EventLog::watch`]); its
/// connection writes the answer before them. A watch past the cap of those open is refused. A watch whose connection
/// no longer waits for its answer is marked gone, and dropped as a watch whose reader has gone is.
fn answer_watch(world: &mut World, call: &Call, watch: Watch, reply: &mpsc::Sender<Answer>) {
    let Request::Watch { since } = call.request else {
        // INTENTIONAL: the client may have stopped waiting; there is nobody left to tell.
        let _ = reply.send(answer(world, call, None));
        return;
    };
    let found = call
        .require_session()
        .and_then(|session| Ok((session, event_log(world)?)));
    let (session, mut log) = match found {
        Ok(found) => found,
        Err(failure) => {
            // INTENTIONAL: as above.
            let _ = reply.send(failure.into());
            return;
        }
    };
    let state = watch.state.clone();
    let answer = match log.watch(session, since, watch) {
        Ok(watching) => Answer::done(watching),
        Err(failure) => failure.into(),
    };
    if reply.send(answer).is_err() {
        state.reader_gone();
    }
}

/// The event log, which every canvas has.
fn event_log(world: &mut World) -> Result<Mut<'_, EventLog>, Failure> {
    world.get_resource_mut::<EventLog>().ok_or_else(|| {
        Failure::new(
            Code::Internal,
            "the canvas has no event log",
            "this is a bug in the canvas: report it with the command",
        )
    })
}

/// The answer to one call, with what the socket's thread kept for it. A request reaches only the boards of the
/// session it comes from. A change the canvas made for a session ends that session's line that its agent is at work
/// (canvas #79, [`ends_work`]); a request it refused ends none, as the agent is still at it.
fn answer(world: &mut World, call: &Call, kept: Option<Kept>) -> Answer {
    match try_answer(world, call, kept) {
        Ok(answer) => {
            // Looked up first, so that a call of a session with no such line leaves the log unchanged.
            if ends_work(&call.request)
                && let Some(session) = &call.session
                && world
                    .get_resource::<EventLog>()
                    .is_some_and(|log| log.has_work(session))
            {
                world.resource_mut::<EventLog>().end_work(session);
            }
            answer
        }
        Err(failure) => failure.into(),
    }
}

/// Whether `request`, once the canvas has answered it, ends its session's line that its agent is at work (canvas
/// #79): every request that changes what the person sees of the session's boards, or brings one to the front, as the
/// work the line named has become that change. One that only reads, or keeps a content, ends none; nor does a
/// `working`, which sets the line, or the stand-in's input, which is the person's in a test. Each request is named, so
/// that one added later is decided here.
fn ends_work(request: &Request) -> bool {
    match request {
        Request::BoardNew { .. }
        | Request::BoardApply { .. }
        | Request::BoardPatch { .. }
        | Request::BoardRemove { .. }
        | Request::BoardShow { .. }
        | Request::ItemPut { .. }
        | Request::ItemRemove { .. }
        | Request::LayoutSet { .. }
        | Request::StateSet { .. }
        | Request::Clock { .. }
        | Request::NoteAdd { .. }
        | Request::NoteRemove { .. }
        | Request::Say { .. } => true,
        Request::Status
        | Request::Stop
        | Request::Describe
        | Request::BoardList { .. }
        | Request::BoardGet { .. }
        | Request::StateGet { .. }
        | Request::ContentPut { .. }
        | Request::ContentPart { .. }
        | Request::ContentHas { .. }
        | Request::ContentGet { .. }
        | Request::Snapshot { .. }
        | Request::Events { .. }
        | Request::Watch { .. }
        | Request::NoteList { .. }
        | Request::Working { .. }
        | Request::StandIn { .. } => false,
    }
}

fn try_answer(world: &mut World, call: &Call, kept: Option<Kept>) -> Result<Answer, Failure> {
    Ok(match &call.request {
        Request::Status => Answer::done(status(world)),
        // A canvas started for tests lists the requests for tests among those it answers.
        Request::Describe => {
            let mut described = describe::description_when(world.contains_resource::<StandIn>());
            // What this build was built without, of the Symbios family's content (M6).
            described.lacks = crate::grown::lacked()
                .into_iter()
                .map(|(key, feature)| (key.to_owned(), feature.to_owned()))
                .collect();
            Answer::done(described)
        }
        Request::Stop => {
            info!("stopping at a client's request");
            world.write_message(AppExit::Success);
            Answer::done(())
        }
        Request::BoardNew { board, title } => {
            let session = call.require_session()?;
            check_label("title", title)?;
            let looked_at = looked_at(world, session, board);
            let made = world.resource_mut::<Boards>().make(session, board, title)?;
            retab(world, session, board);
            if made.created {
                chime(world, ChimeKind::Board, looked_at);
            }
            Answer::done(made)
        }
        Request::BoardApply {
            board,
            title,
            layout,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
            show,
            reset_state,
            transient,
            ..
        } => {
            let session = call.require_session()?;
            let Some(Kept::Items(items)) = kept else {
                return Err(not_kept(call));
            };
            let looked_at = looked_at(world, session, board);
            let document = Document {
                title: title.as_deref().unwrap_or(board.as_str()).to_owned(),
                items,
                layout: layout.clone(),
                state: state.clone(),
                keys: keys.clone(),
                when: when.clone(),
                clocks: clocks.clone(),
                tracks: tracks.clone(),
                transitions: transitions.clone(),
            };
            let applied = world.resource_mut::<Boards>().apply_marked(
                session,
                board,
                document,
                *reset_state,
                *transient,
            )?;
            if *show {
                bring_back(world, session, board);
            }
            retab(world, session, board);
            if *show {
                world.resource_mut::<Tabs>().show(session, board);
                chime(world, ChimeKind::Show, looked_at);
            }
            if applied.created {
                chime(world, ChimeKind::Board, looked_at);
            }
            Answer::done(applied)
        }
        Request::BoardPatch {
            board,
            changes,
            show,
            transient,
        } => {
            let session = call.require_session()?;
            let Some(Kept::Changes(kept)) = kept else {
                return Err(not_kept(call));
            };
            let looked_at = looked_at(world, session, board);
            let patched = world
                .resource_mut::<Boards>()
                .patch_marked(session, board, changes, kept, *transient)?;
            if *show {
                bring_back(world, session, board);
            }
            retab(world, session, board);
            if *show {
                world.resource_mut::<Tabs>().show(session, board);
                chime(world, ChimeKind::Show, looked_at);
            }
            Answer::done(patched)
        }
        Request::ItemPut {
            board, transient, ..
        } => {
            let session = call.require_session()?;
            let Some(Kept::Item(item)) = kept else {
                return Err(not_kept(call));
            };
            let written = world
                .resource_mut::<Boards>()
                .put_item_marked(session, board, *item, *transient)?;
            retab(world, session, board);
            Answer::done(written)
        }
        Request::ItemRemove { board, item } => {
            let session = call.require_session()?;
            let removed = world
                .resource_mut::<Boards>()
                .remove_item(session, board, item)?;
            retab(world, session, board);
            Answer::done(removed)
        }
        Request::LayoutSet { board, layout } => {
            let session = call.require_session()?;
            let written =
                world
                    .resource_mut::<Boards>()
                    .set_layout(session, board, layout.clone())?;
            retab(world, session, board);
            Answer::done(written)
        }
        Request::StateGet { board, names } => {
            let session = call.require_session()?;
            Answer::done(world.resource::<Boards>().state(session, board, names)?)
        }
        // Values are no revision: the board's tab is not marked.
        // A value it changes that a `when` of the board follows runs the `when`'s actions, set off by the agent, within
        // the caps of one trigger.
        Request::StateSet { board, values } => {
            let session = call.require_session()?;
            let before = crate::actions::before(world.resource::<Boards>(), session, board);
            let written = world
                .resource_mut::<Boards>()
                .set_state(session, board, values)?;
            if written.changed
                && let Some(before) = before
                && world.contains_resource::<EventLog>()
            {
                world.resource_scope(|world, mut events: Mut<EventLog>| {
                    crate::actions::follow(
                        Source::Agent,
                        session,
                        board,
                        &before,
                        &mut crate::actions::Budget::default(),
                        &mut world.resource_mut::<Boards>(),
                        &mut events,
                    );
                });
            }
            Answer::done(written)
        }
        // Where a clock stands is no revision either; the agent's move of it is no event. It moves at the instant the
        // frame reads its clocks, as every move in a frame does (canvas #89).
        Request::Clock {
            board,
            clock,
            transport,
            seek,
        } => {
            let session = call.require_session()?;
            let mut boards = world.resource_mut::<Boards>();
            let at = boards.clock_time();
            Answer::done(boards.move_clock(session, board, clock, *seek, *transport, at)?)
        }
        Request::BoardList { all, search } => {
            let session = if *all {
                None
            } else {
                Some(call.require_session()?)
            };
            let boards = world.resource::<Boards>();
            let mut list = boards.list(session);
            // Only the boards that hold each word searched for (canvas #34).
            if let Some(search) = search {
                let words = search_words(search)?;
                let store = world.get_resource::<crate::store::Store>();
                list.boards.retain(|summary| {
                    boards
                        .find(&summary.session, &summary.board)
                        .is_some_and(|board| crate::search::matches(board, &words, store))
                });
            }
            Answer::done(list)
        }
        Request::BoardGet { board, revision } => {
            let session = call.require_session()?;
            Answer::done(world.resource::<Boards>().get(session, board, *revision)?)
        }
        Request::BoardRemove { board } => {
            let session = call.require_session()?;
            let removed = world.resource_mut::<Boards>().remove(session, board)?;
            world.resource_mut::<Tabs>().remove(session, board);
            if let Some(mut stand_in) = world.get_resource_mut::<StandIn>() {
                stand_in.forget(session, board);
            }
            Answer::done(removed)
        }
        Request::BoardShow { board, full } => {
            let session = call.require_session()?;
            if world.resource::<Boards>().find(session, board).is_none() {
                return Err(no_such_board(board));
            }
            // An archived board is brought back, with its tab, at the end (canvas #33).
            if world
                .resource_mut::<Boards>()
                .archive(session, board, false)?
            {
                retab(world, session, board);
            }
            let looked_at = looked_at(world, session, board);
            let mut tabs = world.resource_mut::<Tabs>();
            tabs.show(session, board);
            if let Some(full) = full {
                tabs.set_full(*full);
            }
            let shown = BoardShown {
                board: board.clone(),
                full: tabs.full(),
            };
            chime(world, ChimeKind::Show, looked_at);
            Answer::done(shown)
        }
        Request::ContentPut { .. }
        | Request::ContentPart { .. }
        | Request::ContentHas { .. }
        | Request::ContentGet { .. } => {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "`{}` reached the app, and the socket's thread answers it",
                    call.request.command()
                ),
                "this is a bug in the canvas: report it with the command",
            ));
        }
        Request::Snapshot { .. } => {
            return Err(Failure::new(
                Code::Internal,
                "`snapshot` was to be answered in one frame, and a picture takes several",
                "this is a bug in the canvas: report it with the command",
            ));
        }
        // Only a canvas started for tests takes it; one with a window refuses it.
        Request::StandIn { board, input, size } => {
            let session = call.require_session()?;
            Answer::done(stand_in::answer(world, session, board, input, *size)?)
        }
        // A call that asks to wait comes with its wait, and is answered by `answer_events`.
        Request::Events { since, until, .. } => {
            let session = call.require_session()?;
            Answer::done(event_log(world)?.page(session, *since, *until))
        }
        // An agent's note is no event, and marks the board's tab without bringing it to the front.
        Request::NoteAdd {
            board,
            text,
            item,
            point,
            at,
            node,
            to,
        } => {
            let session = call.require_session()?;
            let spot = Spot {
                item: item.clone(),
                point: *point,
                at: *at,
                node: node.clone(),
            };
            let note = world.resource_mut::<Boards>().add_note(
                session,
                board,
                Source::Agent,
                text.clone(),
                spot,
                *to,
            )?;
            world.resource_mut::<Tabs>().call(session, board);
            Answer::done(NoteAdded {
                board: board.clone(),
                note: note.note,
            })
        }
        // An agent's line is no event, and marks the board's tab without bringing it to the front, as a note does. It
        // answers where the session's log stood as the entry was made, read in this system, which no event of the
        // person's comes between, so that the events after it are exactly those that came after the entry.
        Request::Say { board, item, spans } => {
            let session = call.require_session()?;
            let looked_at = looked_at(world, session, board);
            let entry = world.resource_mut::<Boards>().say(
                session,
                board,
                item,
                Source::Agent,
                spans.clone(),
            )?;
            let since = event_log(world)?.newest(session);
            world.resource_mut::<Tabs>().call(session, board);
            chime(world, ChimeKind::Chat, looked_at);
            Answer::done(Said {
                board: board.clone(),
                item: item.clone(),
                entry,
                since,
            })
        }
        Request::NoteList { board } => {
            let session = call.require_session()?;
            Answer::done(world.resource::<Boards>().note_list(session, board)?)
        }
        Request::NoteRemove { board, note } => {
            let session = call.require_session()?;
            Answer::done(world.resource_mut::<Boards>().remove_note(
                session,
                board,
                *note,
                Source::Agent,
            )?)
        }
        // The agent's own line, that it is at work (canvas #79): no event, no revision, and no tab marked. It is checked
        // before the session's log is touched.
        Request::Working { words, secs } => {
            let session = call.require_session()?;
            let line = check_working(words.as_deref(), *secs)?
                .zip(words.clone())
                .map(|(secs, words)| (words, secs));
            let working = event_log(world)?.work(session, line, Instant::now());
            Answer::done(WorkingSet { working })
        }
        // A watch comes with its connection's channel, and is answered by `answer_watch`.
        Request::Watch { .. } => {
            return Err(Failure::new(
                Code::Internal,
                "`watch` reached the app without the channel its events go down",
                "this is a bug in the canvas: report it with the command",
            ));
        }
    })
}

/// The failure for a call that puts items and reached the app without the socket's thread having kept them.
fn not_kept(call: &Call) -> Failure {
    Failure::new(
        Code::Internal,
        format!(
            "`{}` reached the app without its items kept",
            call.request.command()
        ),
        "this is a bug in the canvas: report it with the command",
    )
}

/// Whether the person looks at the session's board as a request comes (canvas #31): it is in front, in the window that
/// has the keyboard focus. A canvas without a window has nobody looking.
fn looked_at(world: &mut World, session: &Id, board: &Id) -> bool {
    let focused = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some_and(|window| window.focused);
    focused
        && world
            .resource::<Tabs>()
            .front_tab()
            .is_some_and(|tab| tab.session == *session && tab.board == *board)
}

/// An agent's request asks for the chime `kind`, `looked_at` when the person looked at its board as it came: it plays
/// at the end of the frame, unless a rule passes it over (canvas #31, [`crate::chimes::Chimes::ask`]). Only the
/// requests of an agent ask for one; the stand-in's input, the person's and what a board does by itself never do.
fn chime(world: &mut World, kind: ChimeKind, looked_at: bool) {
    world
        .resource_mut::<Boards>()
        .sounds
        .chimes
        .ask(kind, looked_at);
}

/// Brings an archived board back, for a call that shows it once its change is made (canvas #33): best effort, as the
/// change stands whatever comes of it.
fn bring_back(world: &mut World, session: &Id, board: &Id) {
    if let Err(failure) = world
        .resource_mut::<Boards>()
        .archive(session, board, false)
    {
        warn!(
            "board {session}/{board} was shown, and stays archived: {}",
            failure.message
        );
    }
}

/// Brings the board's tab up to date with the board: its title, and its revision, which marks the tab when it
/// changed. A board that is not there has no tab to bring up to date, and an archived one has none (canvas #33): it
/// changes where no one sees it, and shows as it is when it is brought back.
fn retab(world: &mut World, session: &Id, board: &Id) {
    let Some((title, revision)) = world
        .resource::<Boards>()
        .find(session, board)
        .filter(|found| !found.shelf.archived)
        .map(|found| (found.title.clone(), found.revision))
    else {
        return;
    };
    world
        .resource_mut::<Tabs>()
        .put(session, board, &title, revision);
}

/// The canvas's status, with the watches still open, those whose readers have gone dropped first, how each session
/// whose log the canvas holds listens (canvas #46), what the window knows of its person (canvas #21), and the format of
/// its files with the boards it held back as they loaded (canvas #74), and its store (canvas #33).
fn status(world: &mut World) -> Status {
    let (watchers, listening) = world
        .get_resource_mut::<EventLog>()
        .map_or((0, Vec::new()), |mut log| {
            (log.watchers(), log.listening_all())
        });
    let window = crate::presence::window_status(world);
    let boards = world.resource::<Boards>();
    Status {
        app: env!("CARGO_PKG_VERSION").to_owned(),
        protocol: PROTOCOL_VERSION,
        uptime_secs: world.resource::<Started>().0.elapsed().as_secs(),
        sessions: boards.sessions(),
        boards: boards.count(),
        watchers: u32::try_from(watchers).unwrap_or(u32::MAX),
        pid: std::process::id(),
        listening,
        window,
        sound: Some(boards.sounds.status()),
        format: crate::format::FORMAT,
        held_back: boards.held_back().to_vec(),
        // The store, and what the collector did last (canvas #33); none without a store, as in tests.
        store: world.get_resource::<crate::store::Store>().map(|store| {
            let (bytes, cap) = store.holds();
            StoreStatus {
                bytes,
                cap,
                collected: world
                    .get_resource::<crate::collect::Collecting>()
                    .and_then(crate::collect::Collecting::last),
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::{Change, Content, Item, ItemSet};

    use super::*;
    use crate::control::tests::TestDir;
    use crate::items;
    use crate::store::Store;

    fn world_with_inbox() -> (World, mpsc::Sender<Envelope>) {
        let (calls, inbox) = mpsc::channel();
        let mut world = World::new();
        world.init_resource::<Messages<AppExit>>();
        world.init_resource::<Boards>();
        world.init_resource::<Tabs>();
        world.insert_resource(Inbox::new(inbox));
        world.insert_resource(Started(Instant::now()));
        world.init_resource::<EventLog>();
        (world, calls)
    }

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// The answer to `request` from `session`, or from no session.
    fn from(world: &mut World, session: Option<&str>, request: Request) -> Answer {
        answer(world, &Call::new(session.map(id), request), None)
    }

    /// The answer to an `item_put` of a text from `session`, its content kept in `store` first, as the socket's
    /// thread keeps it.
    fn put_text(
        world: &mut World,
        store: &Store,
        session: &str,
        board: &str,
        text: &str,
    ) -> Answer {
        let item = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("note"),
            title: None,
            caption: None,
            content: Content::Text { text: text.into() },
        };
        let kept = items::keep(store, &item).unwrap();
        let request = Request::ItemPut {
            board: id(board),
            item,
            transient: false,
        };
        answer(
            world,
            &Call::new(Some(id(session)), request),
            Some(Kept::Item(Box::new(kept))),
        )
    }

    fn done(answer: Answer) -> serde_json::Value {
        match answer {
            Answer::Done(result) => result,
            Answer::Failed(failure) => panic!("failed: {failure:?}"),
        }
    }

    fn failed(answer: Answer) -> Failure {
        match answer {
            Answer::Failed(failure) => failure,
            Answer::Done(result) => panic!("done: {result}"),
        }
    }

    fn board_new(board: &str, title: &str) -> Request {
        Request::BoardNew {
            board: id(board),
            title: title.to_owned(),
        }
    }

    fn ask(calls: &mpsc::Sender<Envelope>, request: Request) -> mpsc::Receiver<Answer> {
        ask_waiting(calls, request, None)
    }

    /// [`ask`], for a call that waits as `wait` says, as the socket's thread hands over an `events` call.
    fn ask_waiting(
        calls: &mpsc::Sender<Envelope>,
        request: Request,
        wait: Option<Waiting>,
    ) -> mpsc::Receiver<Answer> {
        let (reply, answer) = mpsc::channel();
        let call = Call::new(Some(Id::new("s1").unwrap()), request);
        calls
            .send(Envelope {
                call,
                kept: None,
                reply,
                wait,
                watch: None,
            })
            .unwrap();
        answer
    }

    fn exits(world: &World) -> Vec<AppExit> {
        let messages = world.resource::<Messages<AppExit>>();
        messages.get_cursor().read(messages).cloned().collect()
    }

    #[test]
    fn every_call_waiting_is_answered_in_one_frame_in_order() {
        let (mut world, calls) = world_with_inbox();
        let first = ask(&calls, Request::Status);
        let second = ask(&calls, Request::Status);

        answer_calls(&mut world);

        for answer in [first, second] {
            assert!(answer.try_recv().unwrap().is_ok());
        }
        assert!(exits(&world).is_empty());
    }

    #[test]
    fn status_names_the_build_the_protocol_and_the_process() {
        let (mut world, calls) = world_with_inbox();
        let answer = ask(&calls, Request::Status);

        answer_calls(&mut world);

        let Answer::Done(result) = answer.try_recv().unwrap() else {
            panic!("status failed");
        };
        let status: Status = serde_json::from_value(result).unwrap();
        assert_eq!(status.app, env!("CARGO_PKG_VERSION"));
        // The build a description's `since` is compared with is the one a running canvas reports.
        assert_eq!(status.app, symbios_canvas_protocol::describe::BUILD);
        assert_eq!(status.protocol, PROTOCOL_VERSION);
        assert_eq!(status.pid, std::process::id());
        // The format of its files on disk, and no board held back, which `held_back` then leaves out (canvas #74).
        assert_eq!(status.format, crate::format::FORMAT);
        assert!(status.held_back.is_empty());
    }

    #[test]
    fn status_says_how_each_session_listens_before_and_after_a_page_a_waiting_call_and_a_watch() {
        let (mut world, calls) = world_with_inbox();
        let listening =
            |world: &mut World| done(from(world, None, Request::Status))["listening"].clone();
        let none = listening(&mut world);
        for _ in 0..3 {
            world.resource_mut::<EventLog>().press(
                crate::boards::Source::StandIn,
                &id("s1"),
                &id("song"),
                &id("play"),
                "Play",
            );
        }
        world.resource_mut::<EventLog>().press(
            crate::boards::Source::StandIn,
            &id("s0"),
            &id("song"),
            &id("play"),
            "Play",
        );
        let unread = listening(&mut world);

        let page = ask(
            &calls,
            Request::Events {
                since: 1,
                wait_secs: 0,
                peek: false,
                until: None,
            },
        );
        answer_calls(&mut world);
        let made = listening(&mut world);
        let page = done(page.try_recv().unwrap());
        // Its connection writes it, and tells the app so.
        world
            .resource_mut::<EventLog>()
            .written(&super::super::Written {
                session: id("s1"),
                events: Some((2, 3)),
            });
        let paged = listening(&mut world);
        world
            .resource_mut::<EventLog>()
            .rewind(crate::heard::LISTEN_AFTER);
        let quiet = listening(&mut world);
        let waits = ask_waiting(
            &calls,
            Request::Events {
                since: 3,
                wait_secs: 20,
                peek: false,
                until: None,
            },
            Some(waiting_for(20)),
        );
        answer_calls(&mut world);
        let waiting = listening(&mut world);
        let (reply, _answer) = mpsc::channel();
        let (lines, _received) = mpsc::channel();
        let state = std::sync::Arc::new(super::super::WatchState::default());
        calls
            .send(Envelope {
                call: Call::new(Some(id("s1")), Request::Watch { since: 0 }),
                kept: None,
                reply,
                wait: None,
                watch: Some(Watch {
                    lines,
                    state: state.clone(),
                }),
            })
            .unwrap();
        answer_calls(&mut world);
        let watched = listening(&mut world);

        assert_eq!(
            none,
            serde_json::json!([]),
            "a canvas that holds no session"
        );
        assert_eq!(
            unread,
            serde_json::json!([
                {"session": "s0", "watches": 0, "waiting": 0, "read": 0, "newest": 1, "looked": null},
                {"session": "s1", "watches": 0, "waiting": 0, "read": 0, "newest": 3, "looked": null}
            ]),
            "ordered by session"
        );
        assert_eq!(page["next"], 3);
        assert_eq!(
            (&made[1]["read"], &made[1]["looked"]),
            (&serde_json::json!(0), &serde_json::Value::Null),
            "a page made and not yet written gives nothing, and is no look"
        );
        let s1 = &paged[1];
        assert_eq!(
            (&s1["read"], &s1["newest"], &s1["waiting"]),
            (
                &serde_json::json!(3),
                &serde_json::json!(3),
                &serde_json::json!(0)
            )
        );
        let looked = s1["looked"].as_f64().expect("looked, once answered");
        assert!((looked - crate::events::now()).abs() < 5.0, "{looked}");
        assert_eq!(quiet[1]["looked"], s1["looked"], "looked stays");
        assert!(waits.try_recv().is_err(), "the call waits");
        assert_eq!(waiting[1]["waiting"], 1);
        assert_eq!(
            (&watched[1]["watches"], &watched[1]["read"]),
            (&serde_json::json!(1), &serde_json::json!(3))
        );
        assert_eq!(watched[0]["watches"], 0, "s0 has none");
    }

    #[test]
    fn stop_answers_null_and_ends_the_app_as_closing_its_window_does() {
        let (mut world, calls) = world_with_inbox();
        let answer = ask(&calls, Request::Stop);

        answer_calls(&mut world);

        assert_eq!(
            answer.try_recv().unwrap(),
            Answer::Done(serde_json::Value::Null)
        );
        assert_eq!(exits(&world), [AppExit::Success]);
    }

    fn waiting_for(secs: u64) -> Waiting {
        Waiting {
            until: Instant::now() + std::time::Duration::from_secs(secs),
            empty: std::sync::Arc::new(std::sync::OnceLock::new()),
            caller: std::sync::Arc::default(),
        }
    }

    #[test]
    fn events_are_answered_at_once_when_there_are_some_and_a_call_that_waits_is_answered_by_the_next()
     {
        let (mut world, calls) = world_with_inbox();
        let events = |since, wait_secs| Request::Events {
            since,
            wait_secs,
            peek: false,
            until: None,
        };
        let pressed = |world: &mut World| {
            world.resource_mut::<EventLog>().press(
                crate::boards::Source::StandIn,
                &id("s1"),
                &id("song"),
                &id("play"),
                "Play",
            )
        };

        // None yet: a call that does not wait gets the empty page, one that waits gets nothing in this frame.
        let at_once = ask(&calls, events(0, 0));
        let wait = waiting_for(20);
        let waits = ask_waiting(&calls, events(0, 20), Some(wait.clone()));
        let without_session = {
            let (reply, answer) = mpsc::channel();
            calls
                .send(Envelope {
                    call: Call::new(None, events(0, 20)),
                    kept: None,
                    reply,
                    wait: Some(waiting_for(20)),
                    watch: None,
                })
                .unwrap();
            answer
        };
        answer_calls(&mut world);
        let empty = done(at_once.try_recv().unwrap());
        let unanswered = waits.try_recv();
        let left = wait.empty.get().cloned();

        // The press answers the waiting call in its frame, with what a call from its `since` would get.
        let seq = pressed(&mut world);
        let woken = done(waits.try_recv().unwrap());
        // With an event after its `since`, a call that would wait is answered at once.
        let found = ask_waiting(&calls, events(0, 20), Some(waiting_for(20)));
        answer_calls(&mut world);

        assert_eq!(
            empty,
            serde_json::json!({"events": [], "next": 0, "dropped": 0})
        );
        assert_eq!(unanswered, Err(mpsc::TryRecvError::Empty));
        assert_eq!(
            left,
            Some(Answer::done(
                serde_json::json!({"events": [], "next": 0, "dropped": 0})
            ))
        );
        assert_eq!(
            failed(without_session.try_recv().unwrap()).code,
            Code::SessionRequired
        );
        assert_eq!(seq, 1);
        assert_eq!(woken["events"][0]["kind"], "press");
        assert_eq!(woken["events"][0]["payload"]["label"], "Play");
        assert_eq!(woken["next"], 1);
        assert_eq!(done(found.try_recv().unwrap()), woken);
        assert_eq!(world.resource::<EventLog>().waiting(&id("s1")), 0);
    }

    #[test]
    fn a_call_whose_wait_is_over_when_the_app_takes_it_is_answered_the_empty_page_and_does_not_wait()
     {
        let (mut world, calls) = world_with_inbox();
        let over = Waiting {
            until: Instant::now() - std::time::Duration::from_millis(1),
            empty: std::sync::Arc::new(std::sync::OnceLock::new()),
            caller: std::sync::Arc::default(),
        };
        let answer = ask_waiting(
            &calls,
            Request::Events {
                since: 0,
                wait_secs: 20,
                peek: false,
                until: None,
            },
            Some(over.clone()),
        );

        answer_calls(&mut world);

        let empty = serde_json::json!({"events": [], "next": 0, "dropped": 0});
        assert_eq!(done(answer.try_recv().unwrap()), empty);
        assert_eq!(
            over.empty.get(),
            Some(&Answer::done(empty)),
            "left for the connection, whose wait may end first"
        );
        assert_eq!(world.resource::<EventLog>().waiting(&id("s1")), 0);
    }

    #[test]
    fn a_watch_is_answered_where_it_starts_its_events_follow_and_status_counts_the_watchers() {
        let (mut world, calls) = world_with_inbox();
        let pressed = |world: &mut World, session: &str| {
            world.resource_mut::<EventLog>().press(
                crate::boards::Source::StandIn,
                &id(session),
                &id("song"),
                &id("play"),
                "Play",
            )
        };
        pressed(&mut world, "s1");
        let watch = |calls: &mpsc::Sender<Envelope>, session: Option<&str>, since: u64| {
            let (reply, answer) = mpsc::channel();
            let (lines, received) = mpsc::channel();
            let state = std::sync::Arc::new(super::super::WatchState::default());
            calls
                .send(Envelope {
                    call: Call::new(session.map(id), Request::Watch { since }),
                    kept: None,
                    reply,
                    wait: None,
                    watch: Some(Watch {
                        lines,
                        state: state.clone(),
                    }),
                })
                .unwrap();
            (answer, received, state)
        };
        let status =
            |world: &mut World| done(from(world, None, Request::Status))["watchers"].clone();
        let before = status(&mut world);

        let (answer, received, _) = watch(&calls, Some("s1"), 0);
        let (other_answer, other_received, other_state) = watch(&calls, Some("s2"), 7);
        let (refused, _, _) = watch(&calls, None, 0);
        answer_calls(&mut world);
        let both = status(&mut world);
        pressed(&mut world, "s1");
        other_state.reader_gone();
        let one = status(&mut world);

        assert_eq!(before, 0);
        assert_eq!(
            done(answer.try_recv().unwrap()),
            serde_json::json!({"since": 0, "dropped": 0})
        );
        assert_eq!(
            done(other_answer.try_recv().unwrap()),
            serde_json::json!({"since": 0, "dropped": 0}),
            "a since past the newest event reads as 0"
        );
        assert_eq!(
            failed(refused.try_recv().unwrap()).code,
            Code::SessionRequired
        );
        let lines: Vec<(u64, bool)> = received
            .try_iter()
            .flat_map(|line| match line {
                super::super::WatchLine::Kept(backlog) => backlog
                    .lines()
                    .map(|(seq, _)| (seq, false))
                    .collect::<Vec<_>>(),
                super::super::WatchLine::New { seq, .. } => vec![(seq, true)],
            })
            .collect();
        assert_eq!(
            lines,
            [(1, false), (2, true)],
            "the event kept, then the new one"
        );
        assert!(other_received.try_recv().is_err(), "s2 has had no event");
        assert_eq!((both, one), (serde_json::json!(2), serde_json::json!(1)));
        // Without its channel, a watch is a bug, and says so.
        assert_eq!(
            failed(from(&mut world, Some("s1"), Request::Watch { since: 0 })).code,
            Code::Internal
        );
    }

    #[test]
    fn a_snapshot_is_taken_over_frames_and_not_answered_in_the_frame_it_came() {
        let (mut world, calls) = world_with_inbox();
        // A canvas without a window has no snapshots: it refuses at once, and says why.
        let headless = ask(
            &calls,
            Request::Snapshot {
                board: id("plan"),
                item: None,
                size: None,
                moments: None,
                full: false,
                look: false,
            },
        );
        answer_calls(&mut world);
        let Answer::Failed(failure) = headless.try_recv().unwrap() else {
            panic!("a canvas without a window took a snapshot");
        };
        assert!(
            failure.message.contains("CANVAS_HEADLESS"),
            "{}",
            failure.message
        );

        // With a window, the call waits its turn for a picture; the frame does not answer it.
        world.init_resource::<crate::snapshot::Snapshots>();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        let taken = ask(
            &calls,
            Request::Snapshot {
                board: id("plan"),
                item: None,
                size: None,
                moments: None,
                full: false,
                look: false,
            },
        );
        answer_calls(&mut world);
        assert!(matches!(taken.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    /// A request of every command the protocol has, in its order.
    fn every_request() -> Vec<Request> {
        let item = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("note"),
            title: None,
            caption: None,
            content: Content::Text { text: "n".into() },
        };
        vec![
            Request::Status,
            Request::Stop,
            Request::Describe,
            board_new("plan", "The plan"),
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: Default::default(),
                show: false,
                reset_state: false,
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                transient: false,
            },
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![],
                show: false,
                transient: false,
            },
            Request::BoardList {
                all: false,
                search: None,
            },
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
            Request::BoardRemove { board: id("plan") },
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
            Request::ItemPut {
                board: id("plan"),
                item,
                transient: false,
            },
            Request::ItemRemove {
                board: id("plan"),
                item: id("note"),
            },
            Request::LayoutSet {
                board: id("plan"),
                layout: None,
            },
            Request::StateGet {
                board: id("plan"),
                names: vec![],
            },
            Request::StateSet {
                board: id("plan"),
                values: Default::default(),
            },
            Request::Clock {
                board: id("plan"),
                clock: id("song"),
                transport: Some(symbios_canvas_protocol::Transport::Play),
                seek: None,
            },
            Request::ContentPut {
                bytes: symbios_canvas_protocol::Bytes(b"n".to_vec()),
            },
            Request::ContentPart {
                hash: symbios_canvas_protocol::ContentHash::of(b"n"),
                size: 1,
                offset: 0,
                bytes: symbios_canvas_protocol::Bytes(b"n".to_vec()),
            },
            Request::ContentHas { hashes: vec![] },
            Request::ContentGet {
                hash: symbios_canvas_protocol::ContentHash::of(b"n"),
                offset: None,
            },
            Request::Snapshot {
                board: id("plan"),
                item: None,
                size: None,
                moments: None,
                full: false,
                look: false,
            },
            Request::Events {
                since: 0,
                wait_secs: 0,
                peek: false,
                until: None,
            },
            Request::Watch { since: 0 },
            Request::NoteAdd {
                board: id("plan"),
                text: "n".into(),
                item: None,
                point: None,
                at: None,
                node: None,
                to: None,
            },
            Request::NoteList { board: id("plan") },
            Request::NoteRemove {
                board: id("plan"),
                note: 1,
            },
            Request::Say {
                board: id("plan"),
                item: id("chat"),
                spans: vec![symbios_canvas_protocol::Span::plain("hi")],
            },
            Request::Working {
                words: Some("n".into()),
                secs: None,
            },
            Request::StandIn {
                board: id("plan"),
                input: vec![],
                size: None,
            },
        ]
    }

    fn working(words: &str, secs: Option<u32>) -> Request {
        Request::Working {
            words: Some(words.to_owned()),
            secs,
        }
    }

    /// The line that its agent is at work which `status` reports of `session`, or null.
    fn works(world: &mut World, session: &str) -> serde_json::Value {
        let listening = done(from(world, None, Request::Status))["listening"].clone();
        listening
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["session"] == session)
            .map_or(serde_json::Value::Null, |entry| entry["working"].clone())
    }

    #[test]
    fn working_sets_the_sessions_own_line_which_status_reports_and_makes_no_event_and_no_tab() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        let before = now();

        let set = done(from(
            &mut world,
            Some("s1"),
            working("running the gate", Some(300)),
        ));

        let line = &set["working"];
        assert_eq!(line["words"], "running the gate");
        assert_eq!(line["secs"], 300);
        let since = line["since"].as_f64().unwrap();
        assert!((before..=now()).contains(&since), "{since}");
        assert_eq!(
            line["until"].as_f64().unwrap(),
            since + 600.0,
            "it goes by itself after twice the time"
        );
        assert_eq!(&works(&mut world, "s1"), line, "status reports the line");
        assert_eq!(works(&mut world, "s2"), serde_json::Value::Null);
        // The agent's own line: no event, no revision, and its board's tab is not marked.
        let mut log = world.resource_mut::<EventLog>();
        assert_eq!(log.newest(&id("s1")), 0);
        assert!(log.page(&id("s1"), 0, None).events.is_empty());
        let boards = world.resource::<Boards>();
        assert_eq!(boards.find(&id("s1"), &id("plan")).unwrap().revision, 1);

        // Another one replaces it, a minute when it gives no time, and one without words takes it back.
        let next = done(from(
            &mut world,
            Some("s1"),
            working("writing the report", None),
        ));
        assert_eq!(next["working"]["words"], "writing the report");
        assert_eq!(next["working"]["secs"], 60);
        assert_eq!(works(&mut world, "s1"), next["working"]);
        let back = done(from(
            &mut world,
            Some("s1"),
            Request::Working {
                words: None,
                secs: None,
            },
        ));
        assert_eq!(back, serde_json::json!({ "working": null }));
        assert_eq!(works(&mut world, "s1"), serde_json::Value::Null);
        // Taken back with none there, it is null again.
        let again = done(from(
            &mut world,
            Some("s1"),
            Request::Working {
                words: None,
                secs: None,
            },
        ));
        assert_eq!(again, serde_json::json!({ "working": null }));
    }

    /// Seconds since the Unix epoch, to the millisecond, as the log says them.
    fn now() -> f64 {
        crate::events::now()
    }

    #[test]
    fn working_needs_a_session_and_a_line_with_a_fault_is_refused_and_leaves_the_one_there() {
        let (mut world, _calls) = world_with_inbox();
        assert_eq!(
            failed(from(&mut world, None, working("x", None))).code,
            Code::SessionRequired
        );
        let stands = done(from(
            &mut world,
            Some("s1"),
            working("running the gate", Some(30)),
        ));

        for (request, code) in [
            (working("", None), Code::BadContent),
            (working("one\ntwo", None), Code::BadContent),
            (working(&"a".repeat(161), None), Code::TooLarge),
            (working("x", Some(0)), Code::BadContent),
            (working("x", Some(3_601)), Code::BadContent),
            (
                Request::Working {
                    words: None,
                    secs: Some(30),
                },
                Code::BadRequest,
            ),
        ] {
            let failure = failed(from(&mut world, Some("s1"), request.clone()));
            assert_eq!(failure.code, code, "{request:?}: {failure:?}");
            assert_eq!(
                works(&mut world, "s1"),
                stands["working"],
                "{request:?} changed nothing"
            );
        }
    }

    #[test]
    fn a_change_the_canvas_made_for_a_session_ends_its_working_line_and_a_read_or_a_refusal_does_not()
     {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        let at_work = |world: &mut World| {
            done(from(world, Some("s1"), working("on it", Some(600))));
            done(from(world, Some("s2"), working("elsewhere", Some(600))));
        };
        let stands = |world: &mut World| works(world, "s1") != serde_json::Value::Null;

        // What only reads ends nothing.
        at_work(&mut world);
        for request in [
            Request::Status,
            Request::Describe,
            Request::BoardList {
                all: false,
                search: None,
            },
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
            Request::StateGet {
                board: id("plan"),
                names: vec![],
            },
            Request::NoteList { board: id("plan") },
            Request::Events {
                since: 0,
                wait_secs: 0,
                peek: false,
                until: None,
            },
        ] {
            done(from(&mut world, Some("s1"), request.clone()));
            assert!(stands(&mut world), "{request:?} ended the line");
        }
        // Nor does a change the canvas refused: the agent is still at it.
        for request in [
            Request::BoardShow {
                board: id("gone"),
                full: None,
            },
            Request::LayoutSet {
                board: id("gone"),
                layout: None,
            },
            Request::StateSet {
                board: id("gone"),
                values: Default::default(),
            },
            working("", None),
        ] {
            failed(from(&mut world, Some("s1"), request.clone()));
            assert!(stands(&mut world), "{request:?}, refused, ended the line");
        }
        // Each change made ends it, and the line of another session stands.
        let note_add = Request::NoteAdd {
            board: id("plan"),
            text: "n".into(),
            item: None,
            point: None,
            at: None,
            node: None,
            to: None,
        };
        for request in [
            board_new("plan", "The plan, again"),
            board_new("more", "More"),
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
            Request::LayoutSet {
                board: id("plan"),
                layout: None,
            },
            Request::StateSet {
                board: id("plan"),
                values: Default::default(),
            },
            note_add,
            Request::NoteRemove {
                board: id("plan"),
                note: 1,
            },
            Request::BoardRemove { board: id("more") },
            // One the canvas answered, though it found nothing to change.
            Request::BoardRemove { board: id("gone") },
        ] {
            at_work(&mut world);
            assert!(stands(&mut world));
            done(from(&mut world, Some("s1"), request.clone()));
            assert!(!stands(&mut world), "{request:?} left the line");
            assert_eq!(works(&mut world, "s2")["words"], "elsewhere", "{request:?}");
        }
    }

    #[test]
    fn every_request_that_changes_what_a_session_shows_ends_its_working_line_and_no_other() {
        let ending: Vec<&str> = every_request()
            .iter()
            .filter(|request| ends_work(request))
            .map(Request::command)
            .collect();
        assert_eq!(
            ending,
            [
                "board_new",
                "board_apply",
                "board_patch",
                "board_remove",
                "board_show",
                "item_put",
                "item_remove",
                "layout_set",
                "state_set",
                "clock",
                "note_add",
                "note_remove",
                "say",
            ]
        );
    }

    #[test]
    fn describe_lists_exactly_the_requests_this_build_answers() {
        let (mut world, _calls) = world_with_inbox();
        let requests = every_request();
        let commands: Vec<&str> = requests.iter().map(Request::command).collect();
        assert_eq!(commands, Request::COMMANDS, "a request of every command");

        // Every request, from a session, to a canvas with nothing on it: those this build does not answer yet say
        // so, and no other does.
        let not_yet: Vec<&str> = requests
            .into_iter()
            .filter_map(|request| {
                let command = request.command();
                match from(&mut world, Some("s1"), request) {
                    Answer::Failed(failure) if failure.message.contains("yet") => Some(command),
                    _ => None,
                }
            })
            .collect();
        let later: Vec<&str> = describe::NOT_YET
            .iter()
            .map(|(command, _)| *command)
            .collect();
        assert_eq!(not_yet, later);

        let described: describe::Description =
            serde_json::from_value(done(from(&mut world, None, Request::Describe))).unwrap();
        assert_eq!(described.requests, describe::answered());
        assert_eq!(described, describe::description());
        assert_eq!(described.build, env!("CARGO_PKG_VERSION"));
        assert!(
            !described
                .requests
                .iter()
                .any(|command| later.contains(&command.as_str()))
        );
        assert!(
            described
                .requests
                .iter()
                .any(|command| command == "describe")
        );
    }

    #[test]
    fn an_agents_line_marks_its_boards_tab_without_bringing_it_to_the_front_and_is_no_event() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "Plan")));
        let (s1, talk) = (id("s1"), id("talk"));
        let document = Document {
            title: "Talk".into(),
            items: serde_json::from_value(serde_json::json!([
                {"id": "chat", "content": {"kind": "feed", "chat": true}},
                {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"send": "went"}]}
            ]))
            .unwrap(),
            layout: None,
            state: Default::default(),
            keys: Default::default(),
            when: Vec::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        world
            .resource_mut::<Boards>()
            .apply(&s1, &talk, document, false)
            .unwrap();
        world.resource_mut::<Tabs>().restore(&s1, &talk, "Talk", 1);
        world.resource_mut::<Tabs>().look();
        let say = |item: &str| Request::Say {
            board: id("talk"),
            item: id(item),
            spans: vec![symbios_canvas_protocol::Span::plain("Ship it?")],
        };
        let marked = |world: &World| -> Vec<(String, bool)> {
            world
                .resource::<Tabs>()
                .tabs()
                .iter()
                .map(|tab| (tab.board.to_string(), tab.is_marked()))
                .collect()
        };
        let before = marked(&world);

        let said = done(from(&mut world, Some("s1"), say("chat")));
        let after = marked(&world);
        let front = world.resource::<Tabs>().front_tab().unwrap().board.clone();
        let not_feed = failed(from(&mut world, Some("s1"), say("go")));
        let other_session = failed(from(&mut world, Some("s2"), say("chat")));
        let no_session = failed(from(&mut world, None, say("chat")));
        let got = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: talk.clone(),
                revision: None,
            },
        ));

        assert_eq!(
            before,
            [("plan".to_owned(), false), ("talk".to_owned(), false)]
        );
        assert_eq!(
            said,
            serde_json::json!({"board": "talk", "item": "chat", "entry": 1, "since": 0}),
            "the log of `s1` held no event as the line was made"
        );
        assert_eq!(
            after,
            [("plan".to_owned(), false), ("talk".to_owned(), true)]
        );
        assert_eq!(front, id("plan"), "the board in front stays there");
        assert_eq!(not_feed.code, Code::BadRequest);
        assert_eq!(other_session.code, Code::NoSuchBoard);
        assert_eq!(no_session.code, Code::SessionRequired);
        assert_eq!(got["items"][0]["content"]["entries"], 1);
        assert_eq!(
            world.resource_mut::<EventLog>().page(&s1, 0, None).events,
            [],
            "an agent's line is no event"
        );
        // An event of the session's comes, and the next line answers it as where the log stood.
        world.resource_mut::<EventLog>().append(
            &s1,
            &talk,
            Source::Person,
            crate::events::Happened::Chat {
                item: id("chat"),
                entry: 2,
                text: "Yes.".into(),
            },
        );
        let again = done(from(&mut world, Some("s1"), say("chat")));
        assert_eq!((&again["entry"], &again["since"]), (&2.into(), &1.into()));
    }

    #[test]
    fn an_agents_note_marks_its_boards_tab_without_bringing_it_to_the_front_and_is_no_event() {
        let (mut world, _calls) = world_with_inbox();
        for board in ["plan", "review"] {
            done(from(&mut world, Some("s1"), board_new(board, board)));
        }
        world.resource_mut::<Tabs>().look();
        let note_add = |text: &str, to| Request::NoteAdd {
            board: id("review"),
            text: text.into(),
            item: None,
            point: None,
            at: None,
            node: None,
            to,
        };

        let added = done(from(
            &mut world,
            Some("s1"),
            note_add("Is this the one?", None),
        ));
        let tabs = world.resource::<Tabs>();
        let seen: Vec<(String, bool)> = tabs
            .tabs()
            .iter()
            .map(|tab| (tab.board.to_string(), tab.is_marked()))
            .collect();
        let front = tabs.front_tab().unwrap().board.clone();
        let answered = done(from(&mut world, Some("s1"), note_add("Done.", Some(1))));
        let listed = done(from(
            &mut world,
            Some("s1"),
            Request::NoteList {
                board: id("review"),
            },
        ));
        let removed = done(from(
            &mut world,
            Some("s1"),
            Request::NoteRemove {
                board: id("review"),
                note: 2,
            },
        ));
        let other_session = failed(from(&mut world, Some("s2"), note_add("Mine?", None)));

        assert_eq!(added, serde_json::json!({"board": "review", "note": 1}));
        assert_eq!(
            seen,
            [("plan".to_owned(), false), ("review".to_owned(), true)]
        );
        assert_eq!(front, id("plan"), "the board in front stays there");
        assert_eq!(answered["note"], 2);
        assert_eq!(listed["notes"][1]["to"], 1);
        assert_eq!(listed["notes"][0]["by"], "agent");
        assert_eq!(
            removed,
            serde_json::json!({"board": "review", "note": 2, "removed": true})
        );
        assert_eq!(
            other_session.code,
            Code::NoSuchBoard,
            "a session reaches its own boards"
        );
        let events = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        assert!(events.events.is_empty(), "an agent's note is no event");
        assert_eq!(
            world
                .resource::<Boards>()
                .find(&id("s1"), &id("review"))
                .unwrap()
                .revision,
            1,
            "nor a revision"
        );
    }

    #[test]
    fn a_layout_set_makes_a_revision_marks_the_tab_and_names_an_item_the_board_lacks() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-layout");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        done(put_text(&mut world, &store, "s1", "plan", "the plan"));
        world.resource_mut::<Tabs>().look();
        let layout_set = |wire: serde_json::Value| Request::LayoutSet {
            board: id("plan"),
            layout: serde_json::from_value(wire).unwrap(),
        };

        let set = done(from(
            &mut world,
            Some("s1"),
            layout_set(serde_json::json!({"row": [{"item": "note"}]})),
        ));
        let marked = world.resource::<Tabs>().tabs()[0].is_marked();
        let unknown = failed(from(
            &mut world,
            Some("s1"),
            layout_set(serde_json::json!({"row": [{"item": "note"}, {"item": "figure"}]})),
        ));
        let elsewhere = failed(from(
            &mut world,
            Some("s2"),
            layout_set(serde_json::json!({"item": "note"})),
        ));
        let default = done(from(
            &mut world,
            Some("s1"),
            layout_set(serde_json::Value::Null),
        ));

        assert_eq!(set, serde_json::json!({"board": "plan", "revision": 3}));
        assert!(marked, "a new layout marks the tab");
        assert_eq!(unknown.code, Code::BadLayout);
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        assert_eq!(default, serde_json::json!({"board": "plan", "revision": 4}));
    }

    #[test]
    fn two_sessions_keep_boards_side_by_side_and_neither_changes_the_others() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        done(from(
            &mut world,
            Some("s2"),
            board_new("plan", "Road layout"),
        ));

        // s2 renames, removes and shows only its own `plan`; s1's stays as it was.
        done(from(&mut world, Some("s2"), board_new("plan", "Roads")));
        let shown = from(
            &mut world,
            Some("s2"),
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
        );
        let removed = done(from(
            &mut world,
            Some("s2"),
            Request::BoardRemove { board: id("plan") },
        ));
        let not_shown = failed(from(
            &mut world,
            Some("s2"),
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
        ));
        let not_got = failed(from(
            &mut world,
            Some("s2"),
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
        ));

        assert!(shown.is_ok());
        assert_eq!(removed["removed"], true);
        assert_eq!(not_shown.code, Code::NoSuchBoard);
        assert_eq!(not_got.code, Code::NoSuchBoard);
        let s1 = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
        ));
        assert_eq!(
            (s1["title"].as_str(), s1["revision"].as_u64()),
            (Some("The plan"), Some(1))
        );
        let tabs: Vec<(String, String)> = world
            .resource::<Tabs>()
            .tabs()
            .iter()
            .map(|tab| (tab.session.to_string(), tab.title.clone()))
            .collect();
        assert_eq!(tabs, [("s1".to_owned(), "The plan".to_owned())]);
    }

    #[test]
    fn a_document_makes_the_board_and_its_tab_and_the_same_document_again_changes_nothing() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-apply");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let apply = |world: &mut World, caption: &str| {
            let items = vec![Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("note"),
                title: None,
                caption: Some(caption.into()),
                content: Content::Text {
                    text: "the plan".into(),
                },
            }];
            let kept = items::keep_document(
                &store,
                None,
                &items,
                None,
                &Default::default(),
                (&Default::default(), &[], &Default::default()),
                (&[], &[]),
            )
            .unwrap();
            let request = Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                board: id("plan"),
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
            answer(
                world,
                &Call::new(Some(id("s1")), request),
                Some(Kept::Items(kept)),
            )
        };

        let made = done(apply(&mut world, "first"));
        world.resource_mut::<Tabs>().look();
        let again = done(apply(&mut world, "first"));
        let unmarked = world.resource::<Tabs>().tabs()[0].is_marked();
        let changed = done(apply(&mut world, "second"));
        let marked = world.resource::<Tabs>().tabs()[0].is_marked();
        let unkept = failed(from(
            &mut world,
            Some("s1"),
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: Default::default(),
                show: false,
                reset_state: false,
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                transient: false,
            },
        ));

        let applied = |revision: u64, created: bool, changed: bool| serde_json::json!({"board": "plan", "revision": revision, "created": created, "changed": changed});
        assert_eq!(made, applied(1, true, true));
        assert_eq!(again, applied(1, false, false));
        assert_eq!(changed, applied(2, false, true));
        assert!(!unmarked && marked, "only the change marks the tab");
        assert_eq!(
            world.resource::<Tabs>().tabs()[0].title,
            "plan",
            "a document without a title gives the board its id"
        );
        // Items the socket's thread did not keep are a bug, and say so.
        assert_eq!(unkept.code, Code::Internal);
    }

    #[test]
    fn a_patch_is_one_revision_that_marks_the_tab_and_gives_it_its_title() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-patch");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        world.resource_mut::<Tabs>().look();
        let patch = |world: &mut World, changes: Vec<Change>| {
            let kept = items::keep_patch(&store, &changes).unwrap();
            let request = Request::BoardPatch {
                board: id("plan"),
                changes,
                show: false,
                transient: false,
            };
            answer(
                world,
                &Call::new(Some(id("s1")), request),
                Some(Kept::Changes(kept)),
            )
        };
        let note = Change::Put(Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("note"),
            title: None,
            caption: None,
            content: Content::Text {
                text: "the plan".into(),
            },
        });
        let caption = |item: &str| {
            Change::Set(ItemSet {
                item: id(item),
                title: None,
                caption: Some(Some("read me".into())),
                alt: None,
                mark: None,
                marks: None,
            })
        };

        let patched = done(patch(
            &mut world,
            vec![note, caption("note"), Change::Title("Plan B".into())],
        ));
        let tab = world.resource::<Tabs>().tabs()[0].clone();
        let refused = failed(patch(
            &mut world,
            vec![Change::Remove(id("note")), caption("note")],
        ));
        let unkept = failed(from(
            &mut world,
            Some("s1"),
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![],
                show: false,
                transient: false,
            },
        ));
        let board = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
        ));

        assert_eq!(
            patched,
            serde_json::json!({"board": "plan", "revision": 2, "changed": true})
        );
        assert!(tab.is_marked(), "the patch marks the tab");
        assert_eq!(tab.title, "Plan B");
        assert_eq!(refused.code, Code::BadDocument);
        let at: Vec<&str> = refused
            .problems
            .iter()
            .map(|problem| problem.at.as_str())
            .collect();
        assert_eq!(at, ["changes[1]"], "the set after the remove finds no item");
        assert_eq!(unkept.code, Code::Internal);
        assert_eq!(
            (
                board["revision"].as_u64(),
                board["items"][0]["caption"].as_str()
            ),
            (Some(2), Some("read me")),
            "the refused patch changed nothing"
        );
    }

    #[test]
    fn an_item_put_and_removed_makes_revisions_and_marks_the_boards_tab() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-items");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        world.resource_mut::<Tabs>().look();

        let put = done(put_text(&mut world, &store, "s1", "plan", "the plan"));
        let marked = world.resource::<Tabs>().tabs()[0].is_marked();
        world.resource_mut::<Tabs>().look();
        let again = done(put_text(&mut world, &store, "s1", "plan", "the plan"));
        let unmarked = world.resource::<Tabs>().tabs()[0].is_marked();
        let removed = done(from(
            &mut world,
            Some("s1"),
            Request::ItemRemove {
                board: id("plan"),
                item: id("note"),
            },
        ));
        let elsewhere = failed(put_text(&mut world, &store, "s2", "plan", "not here"));

        assert_eq!(
            put,
            serde_json::json!({"board": "plan", "item": "note", "revision": 2, "replaced": false})
        );
        assert!(marked, "a put marks the tab");
        assert_eq!(
            (again["revision"].as_u64(), again["replaced"].as_bool()),
            (Some(2), Some(true))
        );
        assert!(
            !unmarked,
            "a put that changes nothing leaves the tab unmarked"
        );
        assert_eq!(
            removed,
            serde_json::json!({"board": "plan", "item": "note", "revision": 3, "removed": true})
        );
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        let board = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
        ));
        assert_eq!(board["items"], serde_json::json!([]));
    }

    #[test]
    fn boards_list_in_tab_order_and_status_counts_them() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        done(from(
            &mut world,
            Some("s2"),
            board_new("plan", "Road layout"),
        ));
        done(from(&mut world, Some("s1"), board_new("notes", "Notes")));

        let own = done(from(
            &mut world,
            Some("s1"),
            Request::BoardList {
                all: false,
                search: None,
            },
        ));
        let all = done(from(
            &mut world,
            None,
            Request::BoardList {
                all: true,
                search: None,
            },
        ));
        let found = done(from(
            &mut world,
            None,
            Request::BoardList {
                all: true,
                search: Some("PLAN the".into()),
            },
        ));
        let too_long = failed(from(
            &mut world,
            None,
            Request::BoardList {
                all: true,
                search: Some("a".repeat(symbios_canvas_protocol::MAX_SEARCH_BYTES + 1)),
            },
        ));
        let status = done(from(&mut world, None, Request::Status));

        let boards = |list: &serde_json::Value| -> Vec<String> {
            list["boards"]
                .as_array()
                .unwrap()
                .iter()
                .map(|board| {
                    format!(
                        "{}/{}",
                        board["session"].as_str().unwrap(),
                        board["board"].as_str().unwrap()
                    )
                })
                .collect()
        };
        assert_eq!(boards(&own), ["s1/plan", "s1/notes"]);
        assert_eq!(
            boards(&found),
            ["s1/plan"],
            "the words of a title, case aside"
        );
        assert_eq!(too_long.code, Code::TooLarge);
        assert_eq!(boards(&all), ["s1/plan", "s2/plan", "s1/notes"]);
        assert_eq!(
            (status["sessions"].as_u64(), status["boards"].as_u64()),
            (Some(2), Some(3))
        );
    }

    #[test]
    fn board_show_brings_the_tab_to_the_front_and_marks_it() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("plan", "The plan")));
        done(from(&mut world, Some("s1"), board_new("notes", "Notes")));
        world.resource_mut::<Tabs>().pick(0);

        let show = |full| Request::BoardShow {
            board: id("notes"),
            full,
        };
        let shown = done(from(&mut world, Some("s1"), show(None)));

        assert_eq!(shown, serde_json::json!({"board": "notes", "full": false}));
        let tabs = world.resource::<Tabs>();
        let front = tabs.front_tab().unwrap();
        assert_eq!(front.board, id("notes"));
        assert!(front.is_marked());

        // `full` turns the full view on and off, with the board in front; left out, it leaves the view as it is.
        assert_eq!(
            done(from(&mut world, Some("s1"), show(Some(true))))["full"],
            true
        );
        assert_eq!(done(from(&mut world, Some("s1"), show(None)))["full"], true);
        let plan = Request::BoardShow {
            board: id("plan"),
            full: None,
        };
        assert_eq!(
            done(from(&mut world, Some("s1"), plan)),
            serde_json::json!({"board": "plan", "full": true}),
            "another board shows in the full view"
        );
        assert_eq!(
            world
                .resource::<Tabs>()
                .full_tab()
                .map(|tab| tab.board.as_str()),
            Some("plan")
        );
        assert_eq!(
            done(from(&mut world, Some("s1"), show(Some(false))))["full"],
            false
        );
        assert!(!world.resource::<Tabs>().full());
        done(from(&mut world, Some("s1"), show(Some(true))));
        // The board it shows removed, it ends.
        done(from(
            &mut world,
            Some("s1"),
            Request::BoardRemove { board: id("notes") },
        ));
        assert!(!world.resource::<Tabs>().full());
        assert_eq!(
            done(from(
                &mut world,
                Some("s1"),
                Request::BoardShow {
                    board: id("plan"),
                    full: None,
                },
            ))["full"],
            false
        );
    }

    #[test]
    fn an_apply_or_a_patch_with_show_brings_its_tab_to_the_front_once_it_is_done() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-show");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        done(from(&mut world, Some("s1"), board_new("notes", "Notes")));
        let apply = |world: &mut World, show: bool| {
            let kept = items::keep_document(
                &store,
                None,
                &[],
                None,
                &Default::default(),
                (&Default::default(), &[], &Default::default()),
                (&[], &[]),
            )
            .unwrap();
            let request = Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: Default::default(),
                show,
                reset_state: false,
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                transient: false,
            };
            answer(
                world,
                &Call::new(Some(id("s1")), request),
                Some(Kept::Items(kept)),
            )
        };
        let patch = |world: &mut World, change: Change| {
            let changes = vec![change];
            let kept = items::keep_patch(&store, &changes).unwrap();
            let request = Request::BoardPatch {
                board: id("plan"),
                changes,
                show: true,
                transient: false,
            };
            answer(
                world,
                &Call::new(Some(id("s1")), request),
                Some(Kept::Changes(kept)),
            )
        };
        let front = |world: &World| {
            let tab = world.resource::<Tabs>().front_tab().unwrap().clone();
            (tab.board.to_string(), tab.is_marked())
        };

        done(apply(&mut world, false));
        let quiet = front(&world).0;
        // The same document again changes nothing, and still shows the board.
        done(apply(&mut world, true));
        let applied = front(&world);
        world.resource_mut::<Tabs>().pick(0);
        let refused = failed(patch(
            &mut world,
            Change::Set(ItemSet {
                item: id("gone"),
                title: Some(Some("x".into())),
                caption: None,
                alt: None,
                mark: None,
                marks: None,
            }),
        ));
        let after_refusal = front(&world);
        done(patch(&mut world, Change::Title("Plan B".into())));
        let patched = front(&world);

        assert_eq!(quiet, "notes", "a board made without show stays behind");
        assert_eq!(applied, ("plan".to_owned(), true));
        assert_eq!(refused.code, Code::BadDocument);
        assert_eq!(
            after_refusal,
            ("notes".to_owned(), false),
            "a patch refused shows nothing"
        );
        assert_eq!(patched, ("plan".to_owned(), true));
    }

    #[test]
    fn state_is_read_and_set_by_calls_and_a_set_makes_no_revision_and_leaves_the_tab_unmarked() {
        let (mut world, _calls) = world_with_inbox();
        let apply = Request::BoardApply {
            keys: Default::default(),
            when: Vec::new(),
            board: id("song"),
            title: None,
            items: vec![],
            layout: None,
            state: serde_json::from_value(serde_json::json!({"bpm": 90, "key": "Am"})).unwrap(),
            show: false,
            reset_state: false,
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
            transient: false,
        };
        done(answer(
            &mut world,
            &Call::new(Some(id("s1")), apply),
            Some(Kept::Items(vec![])),
        ));
        world.resource_mut::<Tabs>().look();
        let state_set = |values: serde_json::Value| Request::StateSet {
            board: id("song"),
            values: serde_json::from_value(values).unwrap(),
        };
        let state_get = |names: &[&str]| Request::StateGet {
            board: id("song"),
            names: names.iter().map(|name| id(name)).collect(),
        };

        let set = done(from(
            &mut world,
            Some("s1"),
            state_set(serde_json::json!({"bpm": 120})),
        ));
        let marked = world.resource::<Tabs>().tabs()[0].is_marked();
        let same = done(from(
            &mut world,
            Some("s1"),
            state_set(serde_json::json!({"bpm": 120})),
        ));
        let wrong = failed(from(
            &mut world,
            Some("s1"),
            state_set(serde_json::json!({"bpm": "fast"})),
        ));
        let every = done(from(&mut world, Some("s1"), state_get(&[])));
        let one = done(from(&mut world, Some("s1"), state_get(&["key"])));
        let unknown = failed(from(&mut world, Some("s1"), state_get(&["tempo"])));
        let elsewhere = failed(from(&mut world, Some("s2"), state_get(&[])));
        let board = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: id("song"),
                revision: None,
            },
        ));

        assert_eq!(set, serde_json::json!({"board": "song", "changed": true}));
        assert!(
            !marked,
            "values are no revision, and leave the tab as it was"
        );
        assert_eq!(same, serde_json::json!({"board": "song", "changed": false}));
        assert_eq!(
            (wrong.code, wrong.problems[0].at.as_str()),
            (Code::BadDocument, "values.bpm")
        );
        assert_eq!(
            every,
            serde_json::json!({"board": "song", "state": {"bpm": 120, "key": "Am"}})
        );
        assert_eq!(
            one,
            serde_json::json!({"board": "song", "state": {"key": "Am"}})
        );
        assert_eq!(unknown.code, Code::NoSuchState);
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        assert_eq!(
            (&board["revision"], &board["state"]),
            (
                &serde_json::json!(1),
                &serde_json::json!({"bpm": 90, "key": "Am"})
            ),
            "the board gives the starting values its document declares"
        );
    }

    #[test]
    fn a_canvas_with_a_window_refuses_stand_in_input_and_its_description_leaves_the_request_out() {
        let (mut world, _calls) = world_with_inbox();
        done(from(&mut world, Some("s1"), board_new("song", "Song")));
        let stand_in = || Request::StandIn {
            board: id("song"),
            input: vec![],
            size: None,
        };

        let refused = failed(from(&mut world, Some("s1"), stand_in()));
        let described: describe::Description =
            serde_json::from_value(done(from(&mut world, None, Request::Describe))).unwrap();
        world.init_resource::<StandIn>();
        let for_tests: describe::Description =
            serde_json::from_value(done(from(&mut world, None, Request::Describe))).unwrap();

        assert_eq!(refused.code, Code::BadRequest);
        assert!(
            refused
                .message
                .starts_with("only a canvas started for tests takes stand-in input"),
            "{}",
            refused.message
        );
        assert!(
            !described
                .requests
                .iter()
                .any(|command| command == "stand_in")
        );
        assert_eq!(for_tests, describe::description_when(true));
        assert_eq!(
            for_tests.requests.last().map(String::as_str),
            Some("stand_in")
        );
    }

    #[test]
    fn the_stand_ins_input_changes_values_as_the_persons_does_with_no_revision_and_no_tab_mark() {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new("answer-stand-in");
        world.insert_resource(
            Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES).unwrap(),
        );
        world.insert_resource(crate::control::Waker::Headless(mpsc::channel().0));
        world.init_resource::<StandIn>();
        let play = symbios_canvas_protocol::HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("play"),
            title: None,
            caption: None,
            content: serde_json::from_value(
                serde_json::json!({"kind": "button", "label": "Play", "value": "plays"}),
            )
            .unwrap(),
        };
        let apply = Request::BoardApply {
            keys: Default::default(),
            when: Vec::new(),
            board: id("song"),
            title: None,
            items: vec![Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("play"),
                title: None,
                caption: None,
                content: serde_json::from_value(
                    serde_json::json!({"kind": "button", "label": "Play", "value": "plays"}),
                )
                .unwrap(),
            }],
            layout: None,
            state: serde_json::from_value(serde_json::json!({"plays": 0})).unwrap(),
            show: false,
            reset_state: false,
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
            transient: false,
        };
        done(answer(
            &mut world,
            &Call::new(Some(id("s1")), apply),
            Some(Kept::Items(vec![play])),
        ));
        world.resource_mut::<Tabs>().look();
        let press = Request::StandIn {
            board: id("song"),
            input: serde_json::from_value(serde_json::json!([{"click": "play"}])).unwrap(),
            size: None,
        };

        let pressed = done(from(&mut world, Some("s1"), press));
        let marked = world.resource::<Tabs>().tabs()[0].is_marked();
        let paged = world.resource::<StandIn>().has_page(&id("s1"), &id("song"));
        let read = done(from(
            &mut world,
            Some("s1"),
            Request::StateGet {
                board: id("song"),
                names: vec![],
            },
        ));
        let board = done(from(
            &mut world,
            Some("s1"),
            Request::BoardGet {
                board: id("song"),
                revision: None,
            },
        ));
        done(from(
            &mut world,
            Some("s1"),
            Request::BoardRemove { board: id("song") },
        ));

        assert_eq!(
            pressed,
            serde_json::json!({"board": "song", "state": {"plays": 1}})
        );
        assert!(
            !marked,
            "a control's change is no revision, and leaves the tab as it was"
        );
        assert_eq!(read, pressed);
        assert_eq!(board["revision"], serde_json::json!(1));
        assert!(
            paged && !world.resource::<StandIn>().has_page(&id("s1"), &id("song")),
            "the stand-in's page stays with its board, and goes with it"
        );
    }

    #[test]
    fn a_board_request_without_a_session_is_refused_but_a_list_of_all_needs_none() {
        let (mut world, _calls) = world_with_inbox();
        for request in [
            board_new("plan", "The plan"),
            Request::BoardList {
                all: false,
                search: None,
            },
            Request::BoardGet {
                board: id("plan"),
                revision: None,
            },
            Request::BoardRemove { board: id("plan") },
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
            Request::StateGet {
                board: id("plan"),
                names: vec![],
            },
            Request::StateSet {
                board: id("plan"),
                values: Default::default(),
            },
        ] {
            let command = request.command();
            let failure = failed(from(&mut world, None, request));
            assert_eq!(failure.code, Code::SessionRequired, "{command}");
            assert!(failure.hint.contains("CANVAS_SESSION"), "{}", failure.hint);
        }
        assert!(
            from(
                &mut world,
                None,
                Request::BoardList {
                    all: true,
                    search: None,
                }
            )
            .is_ok()
        );
    }

    /// A world as [`world_with_inbox`] makes it, whose sounds play on `silent` with every chime on, and that takes the
    /// stand-in's input (canvas #31); with the board `talk` of `s1`, a feed `chat` and the value `n` a `when` follows,
    /// made without a request, so that it sets off no chime, its tab in front and seen.
    fn chiming(name: &str, silent: &crate::sound::Silent) -> (World, TestDir) {
        let (mut world, _calls) = world_with_inbox();
        let dir = TestDir::new(name);
        world.insert_resource(
            Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES).unwrap(),
        );
        world.insert_resource(crate::control::Waker::Headless(mpsc::channel().0));
        world.init_resource::<StandIn>();
        let mut boards = world.resource_mut::<Boards>();
        boards.sounds = crate::sound::Sounds::new(
            Box::new(silent.clone()),
            symbios_canvas_protocol::SoundSettings::BoardByBoard,
        );
        boards.sounds.chimes = crate::chimes::Chimes::new(&ChimeKind::ALL, None);
        let document = Document {
            title: "Talk".into(),
            items: serde_json::from_value(serde_json::json!([
                {"id": "chat", "content": {"kind": "feed", "chat": true}},
                {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"set": {"n": 1}}]}
            ]))
            .unwrap(),
            layout: None,
            state: serde_json::from_value(serde_json::json!({"n": 0})).unwrap(),
            keys: Default::default(),
            when: serde_json::from_value(
                serde_json::json!([{"changes": "n", "do": [{"send": "counted"}]}]),
            )
            .unwrap(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        boards
            .apply(&id("s1"), &id("talk"), document, false)
            .unwrap();
        world
            .resource_mut::<Tabs>()
            .restore(&id("s1"), &id("talk"), "Talk", 1);
        (world, dir)
    }

    /// The chimes `silent` played, oldest first, each with its notes as the output's log says them.
    fn chimed(silent: &crate::sound::Silent) -> Vec<String> {
        silent
            .heard()
            .into_iter()
            .filter(|heard| matches!(heard.what, crate::sound::Played::Chime(_)))
            .map(|heard| heard.what.to_string())
            .collect()
    }

    fn say(board: &str) -> Request {
        Request::Say {
            board: id(board),
            item: id("chat"),
            spans: vec![symbios_canvas_protocol::Span::plain("Ship it?")],
        }
    }

    fn show(board: &str) -> Request {
        Request::BoardShow {
            board: id(board),
            full: None,
        }
    }

    /// What `status` says of the chimes.
    fn chime_status(world: &mut World) -> serde_json::Value {
        serde_json::to_value(status(world).sound.unwrap().chimes).unwrap()
    }

    #[test]
    fn each_chime_plays_from_its_agents_request_with_its_notes_and_nothing_else_sets_one_off() {
        let silent = crate::sound::Silent::default();
        let (mut world, _dir) = chiming("answer-chimes", &silent);
        let start = Instant::now();
        // Each frame three seconds after the one before, so that no chime is passed over for the one before it.
        let mut frame = 0;
        let mut ring = |world: &mut World| {
            frame += 1;
            world
                .resource_mut::<Boards>()
                .sounds
                .ring(start + std::time::Duration::from_secs(3 * frame));
        };
        let chime = |kind: ChimeKind| crate::sound::Played::Chime(kind).to_string();

        done(from(&mut world, Some("s1"), board_new("plan", "Plan")));
        ring(&mut world);
        assert_eq!(chimed(&silent), [chime(ChimeKind::Board)]);
        assert!(
            chimed(&silent)[0].contains("659.255 Hz, 880 Hz, each 0.09 s, 0.03 s apart"),
            "{:?}",
            chimed(&silent)
        );
        // No consent asked, none given, and no board's sound.
        let sounds = &world.resource::<Boards>().sounds;
        assert!(!sounds.allowed(&id("s1"), &id("plan")) && !sounds.asks(&id("s1"), &id("plan")));
        assert!(sounds.sounding_on(&id("s1"), &id("plan")).is_empty());

        // The board again is no new board, and a change of a board is none either.
        done(from(&mut world, Some("s1"), board_new("plan", "Plan B")));
        ring(&mut world);
        assert_eq!(chimed(&silent).len(), 1);

        done(from(&mut world, Some("s1"), say("talk")));
        ring(&mut world);
        done(from(&mut world, Some("s1"), show("plan")));
        ring(&mut world);
        assert_eq!(
            chimed(&silent),
            [
                chime(ChimeKind::Board),
                chime(ChimeKind::Chat),
                chime(ChimeKind::Show)
            ]
        );
        assert!(
            chimed(&silent)[2].contains("523.251 Hz, 659.255 Hz, 783.991 Hz"),
            "{:?}",
            chimed(&silent)
        );
        assert!(chimed(&silent)[1].contains("of 880 Hz, each"));

        // The stand-in's line, its press, and the `when` an agent's `state_set` sets off set off none.
        done(from(
            &mut world,
            Some("s1"),
            Request::StandIn {
                board: id("talk"),
                input: serde_json::from_value(serde_json::json!([
                    {"chat": "chat", "text": "Yes"}, {"click": "go"}
                ]))
                .unwrap(),
                size: None,
            },
        ));
        ring(&mut world);
        let set = Request::StateSet {
            board: id("talk"),
            values: serde_json::from_value(serde_json::json!({"n": 5})).unwrap(),
        };
        done(from(&mut world, Some("s1"), set));
        ring(&mut world);
        assert_eq!(chimed(&silent).len(), 3, "{:?}", chimed(&silent));
        let entries = world
            .resource::<Boards>()
            .find(&id("s1"), &id("talk"))
            .unwrap()
            .feeds
            .get(&id("chat"))
            .unwrap()
            .entries
            .len();
        assert_eq!(entries, 2, "the stand-in's line was sent");
        assert_eq!(
            chime_status(&mut world),
            serde_json::json!({"on": ["board", "show", "chat"], "played": 3, "passed_over": 0})
        );
    }

    #[test]
    fn a_chime_is_passed_over_for_the_board_in_front_of_the_focused_window_while_typing_and_within_two_seconds()
     {
        let silent = crate::sound::Silent::default();
        let (mut world, _dir) = chiming("answer-chimes-passed", &silent);
        done(from(&mut world, Some("s1"), board_new("plan", "Plan")));
        let now = Instant::now();
        world.resource_mut::<Boards>().sounds.ring(now);
        assert_eq!(chimed(&silent).len(), 1);
        let at = |secs: u64| now + std::time::Duration::from_secs(secs);

        // Within two seconds of it, whatever the kind.
        done(from(&mut world, Some("s1"), say("talk")));
        world
            .resource_mut::<Boards>()
            .sounds
            .ring(now + std::time::Duration::from_millis(1_500));
        assert_eq!(chimed(&silent).len(), 1);

        // The board in front, `talk`, in a window that has the focus: its line and its show are passed over; the
        // show of another board is not, nor a line of the board in front of a window the person is not in.
        let window = world
            .spawn((
                Window {
                    focused: true,
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        done(from(&mut world, Some("s1"), say("talk")));
        world.resource_mut::<Boards>().sounds.ring(at(3));
        done(from(&mut world, Some("s1"), show("talk")));
        world.resource_mut::<Boards>().sounds.ring(at(6));
        assert_eq!(chimed(&silent).len(), 1);
        done(from(&mut world, Some("s1"), show("plan")));
        world.resource_mut::<Boards>().sounds.ring(at(9));
        assert_eq!(chimed(&silent).len(), 2, "the show of a board behind");
        world.get_mut::<Window>(window).unwrap().focused = false;
        done(from(&mut world, Some("s1"), show("talk")));
        world.resource_mut::<Boards>().sounds.ring(at(12));
        assert_eq!(chimed(&silent).len(), 3, "a window the person is not in");
        assert_eq!(
            chime_status(&mut world),
            serde_json::json!({"on": ["board", "show", "chat"], "played": 3, "passed_over": 3})
        );

        // Typing, on a canvas of its own: the stand-in types in the feed's field; the agent's line a moment later is
        // passed over, and one two seconds after the last key is not.
        let silent = crate::sound::Silent::default();
        let (mut world, _dir) = chiming("answer-chimes-typing", &silent);
        done(from(
            &mut world,
            Some("s1"),
            Request::StandIn {
                board: id("talk"),
                input: serde_json::from_value(
                    serde_json::json!([{"chat": "chat", "text": "Wait"}]),
                )
                .unwrap(),
                size: None,
            },
        ));
        let typed = Instant::now();
        done(from(&mut world, Some("s1"), say("talk")));
        world.resource_mut::<Boards>().sounds.ring(typed);
        assert!(chimed(&silent).is_empty(), "while the person types");
        done(from(&mut world, Some("s1"), say("talk")));
        world
            .resource_mut::<Boards>()
            .sounds
            .ring(typed + crate::chimes::TYPING_SPAN);
        assert_eq!(chimed(&silent).len(), 1);
        assert_eq!(
            chime_status(&mut world),
            serde_json::json!({"on": ["board", "show", "chat"], "played": 1, "passed_over": 1})
        );
    }

    #[test]
    fn of_the_chimes_one_frame_asks_for_one_plays_show_before_chat_before_board() {
        let silent = crate::sound::Silent::default();
        let (mut world, dir) = chiming("answer-chimes-frame", &silent);
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let kept = items::keep_document(
            &store,
            None,
            &[],
            None,
            &Default::default(),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap();
        // A board made and brought to the front at once, and a line, in one frame.
        let request = Request::BoardApply {
            keys: Default::default(),
            when: Vec::new(),
            board: id("plan"),
            title: None,
            items: vec![],
            layout: None,
            state: Default::default(),
            show: true,
            reset_state: false,
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
            transient: false,
        };
        done(answer(
            &mut world,
            &Call::new(Some(id("s1")), request),
            Some(Kept::Items(kept)),
        ));
        done(from(&mut world, Some("s1"), say("talk")));
        world.resource_mut::<Boards>().sounds.ring(Instant::now());
        assert_eq!(
            chimed(&silent),
            [crate::sound::Played::Chime(ChimeKind::Show).to_string()]
        );
        assert_eq!(
            chime_status(&mut world),
            serde_json::json!({"on": ["board", "show", "chat"], "played": 1, "passed_over": 2})
        );

        // The frame's end of the inbox plays them: a line and a show, then nothing more after.
        let (calls, inbox) = mpsc::channel();
        world.insert_resource(Inbox::new(inbox));
        let line = ask(&calls, say("talk"));
        let shown = ask(&calls, show("talk"));
        answer_calls(&mut world);
        assert!(line.recv().unwrap().is_ok() && shown.recv().unwrap().is_ok());
        // Within two seconds of the first: both passed over.
        assert_eq!(chimed(&silent).len(), 1);
        assert_eq!(chime_status(&mut world)["passed_over"], 4);
    }
}
