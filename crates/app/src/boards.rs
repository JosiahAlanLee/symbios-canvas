//! The boards: every session's pages, in the order they were made, which is the order of their tabs. A session
//! reaches only its own boards; two sessions can each have a board of one id.
//!
//! A board here is its document at its latest revision: its title, its items, its layout and the names of its state
//! with their starting values; and the values of its state now, which are no revision. An item names its content,
//! which the store keeps, by hash. Each revision is kept on disk as it is made ([`Disk`]), and the values whenever
//! they change: the boards come back at their latest revisions, with their values, when the canvas starts again, and
//! an older revision reads back from there.
//!
//! A board's values follow its document by one rule, whatever declares the names ([`keep_or_start`]): a name keeps
//! its value while the document declares it with a starting value of the value's type, and starts from its starting
//! value when it is new, when its type changes, or when an apply says to start again; a name the document declares no
//! more goes with its value.
//!
//! A change is made to a draft of the board ([`Draft`]): the changes of a patch one after another, or the one change
//! of a put, a remove, a layout or a title, which is a patch of one change. The draft becomes the board's next
//! revision once that is kept on disk, and the values it changes with it ([`Boards::keep`]): what the disk cannot keep
//! changes nothing and fails, so that the window never shows what a restart would lose.
//!
//! A control on a board shows a value its state declares, of the control's type, and so does every action of the
//! board, an item's `do`, a key's or a `when`'s, name values it declares, of the types the actions need: a put of one
//! meets the state as the changes before it left it, and a change that takes away a name a control shows or an action
//! or a `when` names, or gives it another type, fails ([`Draft::shows`], [`Draft::declare`]). What the person changes
//! through a control comes in one way, with where it came from ([`Boards::operate`]), and is written at the end of the
//! frame, at most every [`WRITE_EVERY`] while the person keeps changing it.
//!
//! A board's expressions keep to their cap together as a change leaves the board, counted after those it leaves as they
//! were, so that the one a change brings past the cap is told at that change ([`Draft::past_cap`]); and so do its
//! images' marks, told at the change that gave an item the marks that take them past their cap
//! ([`Draft::past_marks`]).
//!
//! A board's notes (canvas #19) are no revision either ([`crate::notes`]): a revision carries them over as they are,
//! those on items it drops among them, and a note is kept on disk before the board takes it ([`Boards::add_note`]).
//! So are the entries of its feeds (canvas #45), by the feed's id ([`crate::feeds`]): a revision carries them over,
//! and an entry is kept on disk before the board takes it ([`Boards::say`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bevy::app::AppExit;
use bevy::log::{debug, warn};
use bevy::prelude::{MessageReader, Res, ResMut, Resource};
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::action::{Use, check_uses};
use symbios_canvas_protocol::clock::{
    ClockNow, Clocks, Transport, check_beats, item_clock_failure, no_such_clock,
};
use symbios_canvas_protocol::control::Shows;
use symbios_canvas_protocol::expression::{Holder, PastCap, live_failure, past_board_cap};
use symbios_canvas_protocol::scene::{self, MAX_BOARD_SCENES};
use symbios_canvas_protocol::sound::{
    SoundTransport, actions_sounds, item_sound_failure, item_sounds, layout_sounds,
    layout_sounds_without, no_such_sound,
};
use symbios_canvas_protocol::track::Target;
use symbios_canvas_protocol::{
    Action, Board as BoardAnswer, BoardApplied, BoardCreated, BoardList, BoardPatched,
    BoardRemoved, BoardSummary, By, Change, ClockRead, Code, Failure, HeldBack, HeldContent,
    HeldItem, Id, ItemRemoved, ItemSet, ItemWritten, Keys, LayoutWritten, MAX_BOARD_ITEMS,
    MAX_CLOCKS, MAX_KEYS, MAX_NOTES, MAX_STATE_NAMES, MAX_WHENS, Node, NoteList, NotePlace,
    NoteRemoved, Problem, Span, State, StateRead, StateType, StateValue, StateWritten, Track,
    Transition, When, board_costs_past, board_scenes_failure, check_label, check_marks_kind,
    check_note, check_say, check_state_change, check_state_len, past_board_marks,
};

use crate::clocks::{Due, LOOK_AHEAD, Run, cues_play_sound, plays_sound};
use crate::control::Waker;
use crate::controls::ClockShown;
use crate::feeds::Feeds;
use crate::format::{self, FORMAT};
use crate::notes::{Note, Notes, Spot};
use crate::persist::{Disk, LAST_NOTE, Saved, Shelf};
use crate::sound::{Placing, PlayKey, Sounds};

/// One board: whose it is, its document at its latest revision, and the values of its state now.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    /// The session the board belongs to.
    pub session: Id,
    /// The board's id in its session.
    pub id: Id,
    /// Where the board stands in the order the boards were made.
    pub made: u64,
    /// The title on its tab.
    pub title: String,
    /// Its latest revision: 1 when it was made, one more with each change.
    pub revision: u64,
    /// Whether its latest revision is a refresh rather than history (canvas #73): the next revision takes its place on
    /// disk ([`Boards::keep`]).
    pub transient: bool,
    /// Its layout; `None` for the default, one column.
    pub layout: Option<Node>,
    /// Its items, in the order they were put.
    pub items: Vec<HeldItem>,
    /// The names of its state its document declares, each with its starting value.
    pub state: State,
    /// The keys its document binds, each with the actions it runs.
    pub keys: Keys,
    /// The values its document follows, each with the actions it runs as the value changes.
    pub when: Vec<When>,
    /// The clocks its document declares, by name (canvas #49).
    pub clocks: Clocks,
    /// The tracks its document moves its properties with, each by a clock (canvas #50).
    pub tracks: Vec<Track>,
    /// The properties its document eases to a new value as they change, over a while of the system clock.
    pub transitions: Vec<Transition>,
    /// The values of its state now: one for each name `state` declares, of the type of its starting value.
    pub values: State,
    /// Each clock `clocks` declares as it runs now, by name ([`crate::clocks`]): no revision, as its values are not.
    pub runs: BTreeMap<Id, Run>,
    /// Whether where its clocks stand waits to be kept on disk: after a pause or a seek, and as the canvas ends, but
    /// never while a clock only runs ([`Boards::save_values`]).
    pub clocks_unsaved: bool,
    /// Whether its values have changed since they were last kept on disk: those a call changes are kept before it
    /// answers, and those that could not be moved into place behind a kept revision ([`Boards::keep`]) are written
    /// again a moment later ([`Boards::save_values`]), and at the latest when the canvas ends ([`keep_values`]).
    pub unsaved: bool,
    /// When its values were last written at the end of a frame, for the person's changes or a retry: the person's
    /// changes wait until [`WRITE_EVERY`] after it to be written again ([`Boards::save_values`]).
    pub written: Option<Instant>,
    /// Its notes, oldest first, which no revision holds: kept on disk beside its revisions ([`Boards::add_note`]).
    pub notes: Notes,
    /// The entries of its feeds, by the feed's id, which no revision holds: kept on disk beside its revisions
    /// ([`Boards::say`]).
    pub feeds: Feeds,
    /// The last pick of the pair in the window's tab bar for this revision, `true` for Helpful, which the stand-in's
    /// `rate` step makes as well ([`Boards::rate`]): kept in memory only, so that the next revision, and the board read
    /// back after a restart, start with none (canvas #20).
    pub rated: Option<bool>,
    /// Where the person put it (canvas #33): pinned, archived, and when it was last in use as its file beside its
    /// revisions keeps it ([`Boards::pin`], [`Boards::archive`]).
    pub shelf: Shelf,
    /// When it was last in use, by the system's clock: when it got a revision, or was in front in the window as the
    /// window looked for boards left unused (canvas #33); its shelf keeps it at most once an hour
    /// ([`Boards::archive_unused`]).
    pub used: SystemTime,
}

impl Board {
    fn is(&self, session: &Id, board: &Id) -> bool {
        self.session == *session && self.id == *board
    }

    fn summary(&self) -> BoardSummary {
        BoardSummary {
            board: self.id.clone(),
            session: self.session.clone(),
            title: self.title.clone(),
            revision: self.revision,
            items: u32::try_from(self.items.len()).unwrap_or(u32::MAX),
            pinned: self.shelf.pinned,
            archived: self.shelf.archived,
        }
    }

    fn answer(&self) -> BoardAnswer {
        BoardAnswer {
            board: self.id.clone(),
            session: self.session.clone(),
            title: self.title.clone(),
            revision: self.revision,
            layout: self.layout.clone(),
            items: self.items.clone(),
            state: self.state.clone(),
            keys: self.keys.clone(),
            when: self.when.clone(),
            clocks: self.clocks.clone(),
            tracks: self.tracks.clone(),
            transitions: self.transitions.clone(),
            sound: None,
        }
    }

    /// Its clocks as a page shows them at `now`, by name: where each stands, and its loop.
    pub fn clocks_shown(&self, now: Instant) -> BTreeMap<Id, ClockShown> {
        self.clocks
            .0
            .iter()
            .filter_map(|(name, clock)| {
                let shown = ClockShown {
                    now: self.runs.get(name)?.now(clock, now),
                    looped: clock.loop_range(),
                };
                Some((name.clone(), shown))
            })
            .collect()
    }

    /// Where each of its clocks stands at `now`, by name.
    pub fn clocks_now(&self, now: Instant) -> BTreeMap<Id, ClockNow> {
        self.clocks
            .0
            .iter()
            .filter_map(|(name, clock)| Some((name.clone(), self.runs.get(name)?.now(clock, now))))
            .collect()
    }

    /// Has each clock follow its tempo with the board's values now, as of `now`: a tempo that changed keeps the beat
    /// where it is, and one with no value, or out of range, holds the clock ([`Run::retempo`]).
    fn follow_tempo(&mut self, now: Instant) {
        for (name, clock) in &self.clocks.0 {
            if let Some(run) = self.runs.get_mut(name) {
                run.retempo(clock.tempo_with(&|name| self.values.get(name)), now);
            }
        }
    }

    /// The board as its revision on disk holds it.
    fn saved(&self) -> Saved {
        Saved {
            format: FORMAT,
            transient: self.transient,
            session: self.session.clone(),
            board: self.id.clone(),
            made: self.made,
            title: self.title.clone(),
            revision: self.revision,
            layout: self.layout.clone(),
            items: self.items.clone(),
            state: self.state.clone(),
            keys: self.keys.clone(),
            when: self.when.clone(),
            clocks: self.clocks.clone(),
            tracks: self.tracks.clone(),
            transitions: self.transitions.clone(),
        }
    }
}

/// The clocks `clocks` declares, each standing at the position `kept` gives it, or at 0, paused, with the tempo
/// `values` give it, as of `now`.
fn standing(
    clocks: &Clocks,
    values: &State,
    kept: &BTreeMap<Id, f64>,
    now: Instant,
) -> BTreeMap<Id, Run> {
    clocks
        .0
        .iter()
        .map(|(name, clock)| {
            let position = kept.get(name).copied().unwrap_or(0.0);
            let tempo = clock.tempo_with(&|name| values.get(name));
            (name.clone(), Run::standing(position, tempo, now))
        })
        .collect()
}

/// A board as its revision on disk holds it, its values its starting values, its clocks standing at 0.
impl From<Saved> for Board {
    fn from(saved: Saved) -> Self {
        Self {
            session: saved.session,
            id: saved.board,
            made: saved.made,
            title: saved.title,
            revision: saved.revision,
            transient: saved.transient,
            layout: saved.layout,
            items: saved.items,
            runs: standing(
                &saved.clocks,
                &saved.state,
                &BTreeMap::new(),
                Instant::now(),
            ),
            values: saved.state.clone(),
            state: saved.state,
            keys: saved.keys,
            when: saved.when,
            clocks: saved.clocks,
            tracks: saved.tracks,
            transitions: saved.transitions,
            clocks_unsaved: false,
            unsaved: false,
            written: None,
            notes: Notes::default(),
            feeds: Feeds::new(),
            rated: None,
            shelf: Shelf::default(),
            used: SystemTime::now(),
        }
    }
}

/// The values a board's state holds once its document declares `declared`: for each name, its value in `held` when
/// that is of the type of the name's starting value and keeps its caps, unless `reset`, and its starting value
/// otherwise. A name `declared` does not have is gone, with its value.
pub fn keep_or_start(declared: &State, held: &State, reset: bool) -> State {
    declared
        .iter()
        .map(|(name, start)| {
            let kept = held.get(name).filter(|value| {
                !reset && value.type_of() == start.type_of() && value.check(name.as_str()).is_ok()
            });
            (name.clone(), kept.unwrap_or(start).clone())
        })
        .collect()
}

/// Every board, in the order the boards were made, and the disk that keeps their revisions and their values.
#[derive(Resource, Debug, Default)]
pub struct Boards {
    boards: Vec<Board>,
    /// Where each revision is kept; none for boards kept in memory only, as in tests.
    disk: Option<Disk>,
    /// The place in the order of making that the next new board takes.
    next_made: u64,
    /// The boards held back as they loaded, as a file of each is of a format newer than this build reads (canvas
    /// #74): each stays on disk as it is, and no board is made anew under its id ([`Boards::create`]).
    held_back: Vec<HeldBack>,
    /// When values the disk could not keep are tried again, so that a disk that keeps failing is not tried, and
    /// told of in the log, in every frame.
    retry_at: Option<Instant>,
    /// The time a thread waits to wake the canvas at, for values that wait ([`Boards::wake_when_due`]), so that one
    /// waits at a time.
    waking: Option<Instant>,
    /// The instant the frame's cues ran at, at which the frame reads every clock it tells of or shows
    /// ([`Boards::clock_time`]); none before the first cues ran.
    cued_at: Option<Instant>,
    /// The boards' sounds (canvas #30): what plays, and where the person allowed sound ([`Sounds`]). A new revision
    /// stops the sounds of the items it removes or replaces, and a removed board its sounds ([`Boards::keep`],
    /// [`Boards::remove`]).
    pub sounds: Sounds,
    /// The keys held down on the boards (canvas #97), which a `held` of an action reads ([`Boards::key_held`]).
    held: HeldKeys,
}

/// The keys held down on the boards, by their names (canvas #97), as the last pass of each page found them
/// ([`crate::controls::Controls::hold_keys`]), and for the person's, as the window's key events since then changed
/// them ([`Boards::press_ahead`], canvas #99): what an action that runs between two passes reads, a clock's cue first
/// of all, which runs as a frame begins. Never on disk: a canvas that starts holds none.
#[derive(Debug, Default)]
struct HeldKeys {
    /// The person's, on the board in front of the window: its session and its id, and the keys. None while the
    /// person holds none, or no board is in front.
    person: Option<((Id, Id), Vec<String>)>,
    /// Where a key the person presses counts as held from the frame it goes down in, before a pass has found it down
    /// (canvas #99, [`Boards::press_ahead`]): the board in front as the window's last pass began, where its page
    /// took held keys then, and whether it was drawn in the full view, where Escape is the canvas's. None where the
    /// page took none.
    ahead: Option<((Id, Id), bool)>,
    /// The stand-in's, by the session and the board whose page it holds them on, until a step of it lets them go.
    stand_in: HashMap<(Id, Id), Vec<String>>,
}

/// How long values the disk could not keep wait before they are written again.
const RETRY_AFTER: Duration = Duration::from_secs(1);

/// How much later a board's last use is than the one its shelf keeps before that is written again (canvas #33).
const USE_KEPT_EVERY: Duration = Duration::from_secs(60 * 60);

/// The least time between two writes of a board's values that the person's changes make: while the person keeps
/// dragging a slider or typing, the values are written at most four times a second, and the last change always.
pub const WRITE_EVERY: Duration = Duration::from_millis(250);

/// Where a change of a board's values that no call makes comes from: the person, through a control in the window, or
/// the stand-in, which a canvas started for tests takes in the person's place (`stand_in`); for the changes the
/// actions of a `when` make, the agent, whose `state_set` changed the value the `when` follows ([`crate::actions`]);
/// or a clock of the board, whose cue ran the actions ([`crate::clocks`]).
/// An event says which in its `by` ([`crate::events`]), and the event log keeps it under the same names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The person, in the window.
    Person,
    /// The stand-in, in place of the person, for tests.
    StandIn,
    /// An agent, whose `state_set` changed a value a `when` follows; or, for a note, the agent of the board's session,
    /// which wrote it with `note_add`.
    Agent,
    /// A clock of the board, whose cue ran the actions, or set off the `when` that ran them (canvas #49).
    Clock,
}

impl Source {
    /// Who it is, as the log says it.
    pub fn who(self) -> &'static str {
        match self {
            Self::Person => "the person",
            Self::StandIn => "the stand-in",
            Self::Agent => "a `when` an agent's `state_set` set off",
            Self::Clock => "a clock's cue",
        }
    }

    /// What an event it sets off says in `by`.
    pub fn by(self) -> By {
        match self {
            Self::Person => By::Person,
            Self::StandIn => By::StandIn,
            Self::Agent => By::Agent,
            Self::Clock => By::Clock,
        }
    }
}

impl Boards {
    /// The boards that `disk` keeps, each at its latest revision that reads, with the values of its state that the
    /// disk keeps for the names that revision declares, each of its type; any other name starts from its starting
    /// value; and with its notes. Every revision made from now on, every value set and every note is kept there. A
    /// board a file of which is of a newer format is held back ([`Disk::load`]).
    pub fn open(disk: Disk) -> Result<Self, String> {
        let loaded = disk.load()?;
        let mut boards: Vec<Board> = loaded.boards.into_iter().map(Board::from).collect();
        for board in &mut boards {
            if let Some(values) = disk.load_values(&board.session, &board.id)? {
                board.values = keep_or_start(&board.state, &values, false);
            }
            // Each clock stands still where it was kept, whether or not it ran as the canvas ended.
            let kept = disk
                .load_clocks(&board.session, &board.id)?
                .unwrap_or_default();
            board.runs = standing(&board.clocks, &board.values, &kept, Instant::now());
            if let Some(notes) = disk.load_notes(&board.session, &board.id)? {
                board.notes = notes;
            }
            if let Some(feeds) = disk.load_feeds(&board.session, &board.id)? {
                board.feeds = feeds;
            }
            // In use when it last changed, or when its shelf says it was later (canvas #33); now when neither says.
            board.shelf = disk.load_shelf(&board.session, &board.id)?;
            let changed = disk.written_at(&board.session, &board.id, board.revision);
            let kept = board.shelf.used.and_then(|secs| {
                SystemTime::UNIX_EPOCH.checked_add(Duration::try_from_secs_f64(secs).ok()?)
            });
            if let Some(used) = changed.into_iter().chain(kept).max() {
                board.used = used;
            }
        }
        let next_made = boards
            .iter()
            .map(|board| board.made.saturating_add(1))
            .max()
            .unwrap_or(0);
        Ok(Self {
            boards,
            disk: Some(disk),
            next_made,
            held_back: loaded.held_back,
            retry_at: None,
            waking: None,
            cued_at: None,
            held: HeldKeys::default(),
            sounds: Sounds::default(),
        })
    }

    /// From now on, notes in `store` each content a revision names as it is written, and answers the boards' directory,
    /// for the collector (canvas #33); none for boards kept in memory only.
    pub fn collect_with(&mut self, store: crate::store::Store) -> Option<std::path::PathBuf> {
        let disk = self.disk.as_mut()?;
        disk.name_in(store);
        Some(disk.dir().to_owned())
    }

    /// Every board, in the order the boards were made.
    pub fn all(&self) -> &[Board] {
        &self.boards
    }

    /// The boards held back as they loaded (canvas #74), ordered by session and board.
    pub fn held_back(&self) -> &[HeldBack] {
        &self.held_back
    }

    /// Makes the session's board `board` with `title`, or gives the session's board of that id the title. A new
    /// title is a change, and makes a revision; the title it has already changes nothing, so that running the
    /// command twice leaves the board as it was.
    pub fn make(&mut self, session: &Id, board: &Id, title: &str) -> Result<BoardCreated, Failure> {
        if let Some(found) = self.find(session, board) {
            let mut draft = Draft::of(found, board);
            title.clone_into(&mut draft.title);
            let (revision, _) = self.keep(session, board, draft, false, false)?;
            return Ok(BoardCreated {
                board: board.clone(),
                revision,
                created: false,
            });
        }
        self.create(
            session,
            board,
            Document {
                title: title.to_owned(),
                items: Vec::new(),
                layout: None,
                state: State::new(),
                keys: Keys::default(),
                when: Vec::new(),
                clocks: Clocks::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            },
            false,
        )?;
        Ok(BoardCreated {
            board: board.clone(),
            revision: 1,
            created: true,
        })
    }

    /// [`Boards::apply_marked`], its revision history, as most tests apply a document.
    #[cfg(test)]
    pub fn apply(
        &mut self,
        session: &Id,
        board: &Id,
        document: Document,
        reset: bool,
    ) -> Result<BoardApplied, Failure> {
        self.apply_marked(session, board, document, reset, false)
    }

    /// Makes the session's board `board` what a document says: its title, its items in their order, its layout, the
    /// names of its state with their starting values, and its keys and whens, each checked already
    /// ([`crate::items::keep_document`]). A board the session does not have is made at revision 1, its values its
    /// starting values; on one it has, the document replaces all of them, the items it does not name go, and its
    /// values follow the names it declares ([`keep_or_start`]), each starting again when `reset`. A document the
    /// board is already makes no revision, and leaves its values as they are, unless `reset`. Its revision is a
    /// refresh rather than history when `transient` (canvas #73, [`Boards::keep`]).
    pub fn apply_marked(
        &mut self,
        session: &Id,
        board: &Id,
        document: Document,
        reset: bool,
        transient: bool,
    ) -> Result<BoardApplied, Failure> {
        if self.find(session, board).is_none() {
            self.create(session, board, document, transient)?;
            return Ok(BoardApplied {
                board: board.clone(),
                revision: 1,
                created: true,
                changed: true,
                cut: Vec::new(),
            });
        }
        let draft = Draft::new(board, document);
        let (revision, changed) = self.keep(session, board, draft, reset, transient)?;
        Ok(BoardApplied {
            board: board.clone(),
            revision,
            created: false,
            changed,
            cut: Vec::new(),
        })
    }

    /// [`Boards::patch_marked`], its revision history, as most tests patch a board.
    #[cfg(test)]
    pub fn patch(
        &mut self,
        session: &Id,
        board: &Id,
        changes: &[Change],
        kept: Vec<Result<Option<HeldItem>, Failure>>,
    ) -> Result<BoardPatched, Failure> {
        self.patch_marked(session, board, changes, kept, false)
    }

    /// Changes the session's board by a patch's changes, in their order, each meeting the board as those before it
    /// left it, with what the socket's thread kept of each ([`crate::items::keep_patch`]): together, as one
    /// revision, or not at all. A patch that leaves the board as it was makes no revision. One with problems changes
    /// nothing, and fails with every problem found, each at its change ([`Failure::patch`]); each change is checked
    /// as if those before it had worked, so that a put with a problem is not told again as a problem of a later
    /// change that names its item. The board's images' marks together, then its expressions together, are checked
    /// last, as the patch leaves the board ([`Draft::past_marks`], [`Draft::past_cap`]). Its revision is a refresh
    /// rather than history when `transient` (canvas #73, [`Boards::keep`]).
    pub fn patch_marked(
        &mut self,
        session: &Id,
        board: &Id,
        changes: &[Change],
        kept: Vec<Result<Option<HeldItem>, Failure>>,
        transient: bool,
    ) -> Result<BoardPatched, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        if kept.len() != changes.len() {
            return Err(not_kept_for(format!(
                "with what was kept for {} of its {} changes",
                kept.len(),
                changes.len()
            )));
        }
        let mut draft = Draft::of(found, board);
        let mut problems = Vec::new();
        // The items the puts put and the layout the changes set, each with its last change, in their order.
        let mut brought: Vec<(usize, Brought)> = Vec::new();
        let mut bring = |index: usize, what: Brought| {
            brought.retain(|(_, before)| *before != what);
            brought.push((index, what));
        };
        // The items whose marks the changes gave, by a put or a `set`, each with its last such change, in their order.
        let mut marked: Vec<(usize, Id)> = Vec::new();
        let mut mark = |index: usize, item: &Id| {
            marked.retain(|(_, before)| before != item);
            marked.push((index, item.clone()));
        };
        for (index, (change, kept)) in changes.iter().zip(kept).enumerate() {
            let mut problem = |failure| {
                problems.push(Problem::new(
                    format!("changes[{index}]"),
                    change.item(),
                    failure,
                ));
            };
            match (change, kept) {
                (Change::Put(item), Ok(Some(held))) => {
                    let shown = draft.shows(&held).map_err(|(_, failure)| failure);
                    match shown.and_then(|()| draft.put(held)) {
                        Ok(_) => {
                            bring(index, Brought::Item(item.id.clone()));
                            mark(index, &item.id);
                        }
                        Err(failure) => {
                            draft.stand_in(&item.id, item.content.kind());
                            problem(failure);
                        }
                    }
                }
                // A put with a problem of its own is told as well when the board has no room for it, which is to
                // be mended too.
                (Change::Put(item), Err(failure)) => {
                    problem(failure);
                    if let Err(full) = draft.room_for(&item.id) {
                        problem(full);
                    }
                    draft.stand_in(&item.id, item.content.kind());
                }
                (Change::Put(_), Ok(None)) => {
                    return Err(not_kept_for(format!(
                        "without the item of its put at changes[{index}]"
                    )));
                }
                (Change::Remove(id), _) => {
                    if let Err(failure) = draft.remove(id) {
                        problem(failure);
                    }
                }
                (Change::Set(set), _) => match draft.set(set) {
                    Ok(()) if set.marks.is_some() => mark(index, &set.item),
                    Ok(()) => {}
                    Err(failure) => problem(failure),
                },
                (Change::Layout(layout), _) => match draft.lay_out(layout.clone()) {
                    Ok(()) => bring(index, Brought::Layout),
                    Err(failure) => problem(failure),
                },
                (Change::Title(title), _) => {
                    if let Err(failure) = draft.retitle(title) {
                        problem(failure);
                    }
                }
                (Change::State(names), _) => {
                    if let Err(failure) = draft.declare(names) {
                        problem(failure);
                    }
                }
            }
        }
        if let Some((index, item, failure)) = draft.past_marks(&marked) {
            let failure = Failure {
                message: format!("marks: {}", failure.message),
                ..failure
            };
            problems.push(Problem::new(
                format!("changes[{index}]"),
                Some(item),
                failure,
            ));
        }
        if let Some((index, item, past)) = draft.past_cap(&brought) {
            // A node's failure says its place already, and an item's says it after the item.
            let failure = match item {
                Some(_) => Failure {
                    message: format!("{}: {}", past.at, past.failure.message),
                    ..past.failure
                },
                None => past.failure,
            };
            problems.push(Problem::new(format!("changes[{index}]"), item, failure));
        }
        if !problems.is_empty() {
            return Err(Failure::patch(problems));
        }
        let (revision, changed) = self.keep(session, board, draft, false, transient)?;
        Ok(BoardPatched {
            board: board.clone(),
            revision,
            changed,
            cut: Vec::new(),
        })
    }

    /// Makes a board the session does not have, at revision 1, with what it holds, its values its starting values,
    /// and keeps that revision on disk. Its values need no file of their own until they change: a board without one
    /// starts from its starting values. A board held back as the boards loaded (canvas #74) is not made anew, as its
    /// directory is a newer build's.
    fn create(
        &mut self,
        session: &Id,
        board: &Id,
        document: Document,
        transient: bool,
    ) -> Result<(), Failure> {
        if let Some(held) = self
            .held_back
            .iter()
            .find(|held| held.session == *session && held.board == *board)
        {
            return Err(Failure::new(
                Code::Io,
                format!(
                    "board `{board}` is held back: its {} on disk is of format {}, which a newer build wrote, and this \
                     build, {}, reads format {FORMAT} and older",
                    held.file,
                    held.format,
                    format::BUILD
                ),
                "start the build that wrote it, or give this board another id",
            ));
        }
        let Document {
            title,
            items,
            layout,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
        } = document;
        let made = Board {
            session: session.clone(),
            id: board.clone(),
            made: self.next_made,
            title,
            revision: 1,
            transient,
            layout,
            items,
            runs: standing(&clocks, &state, &BTreeMap::new(), self.clock_time()),
            values: state.clone(),
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
            clocks_unsaved: false,
            unsaved: false,
            written: None,
            notes: Notes::default(),
            feeds: Feeds::new(),
            rated: None,
            shelf: Shelf::default(),
            used: SystemTime::now(),
        };
        if let Some(disk) = &self.disk {
            // A board made anew starts with no revisions on disk. A directory a board of its id left, whose
            // revisions did not read as the boards loaded, is set aside rather than written over.
            if let Some(aside) = disk
                .set_aside(session, board)
                .map_err(|error| not_kept(&made, &error))?
            {
                warn!(
                    "board {session}/{board} is made anew; what was on disk under its id is kept at {}",
                    aside.display()
                );
            }
            disk.save(&made.saved())
                .map_err(|error| not_kept(&made, &error))?;
        }
        self.boards.push(made);
        self.next_made = self.next_made.saturating_add(1);
        Ok(())
    }

    /// The session's boards, or with no session every board, in the order of their tabs.
    pub fn list(&self, session: Option<&Id>) -> BoardList {
        BoardList {
            boards: self
                .boards
                .iter()
                .filter(|board| session.is_none_or(|session| board.session == *session))
                .map(Board::summary)
                .collect(),
        }
    }

    /// The session's board at its latest revision, or at an earlier one, which the disk reads back.
    pub fn get(
        &self,
        session: &Id,
        board: &Id,
        revision: Option<u64>,
    ) -> Result<BoardAnswer, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let answer = match revision {
            Some(0) => Err(Failure::new(
                Code::NoSuchRevision,
                format!("board `{board}` has no revision 0: revisions start at 1"),
                format!("run `canvas board get {board}` for the latest"),
            )),
            Some(asked) if asked > found.revision => Err(Failure::new(
                Code::NoSuchRevision,
                format!(
                    "board `{board}` has no revision {asked}: its latest is {}",
                    found.revision
                ),
                format!("run `canvas board get {board}` for the latest"),
            )),
            Some(asked) if asked < found.revision => self.past(found, asked),
            _ => Ok(found.answer()),
        };
        answer.map(|mut answer| {
            counted(&mut answer.items, &found.feeds);
            answer.sound = self.sounds.board(session, board, &answer.items);
            answer
        })
    }

    /// An earlier revision of a board, read back from the disk.
    fn past(&self, found: &Board, asked: u64) -> Result<BoardAnswer, Failure> {
        self.read_revision(found, asked).map(|saved| BoardAnswer {
            board: saved.board,
            session: saved.session,
            title: saved.title,
            revision: saved.revision,
            layout: saved.layout,
            items: saved.items,
            state: saved.state,
            keys: saved.keys,
            when: saved.when,
            clocks: saved.clocks,
            tracks: saved.tracks,
            transitions: saved.transitions,
            sound: None,
        })
    }

    /// [`Boards::put_item_marked`], its revision history, as most tests put an item.
    #[cfg(test)]
    pub fn put_item(
        &mut self,
        session: &Id,
        board: &Id,
        item: HeldItem,
    ) -> Result<ItemWritten, Failure> {
        self.put_item_marked(session, board, item, false)
    }

    /// Puts an item, its content already kept, on the session's board: a new id at the end, and one the board has
    /// already in its place, which keeps its place in the layout too. A put that changes nothing makes no revision.
    /// A board that holds [`MAX_BOARD_ITEMS`] takes no new item, but its items can still be replaced, and the item
    /// must leave the board's images' marks and its expressions within their caps together ([`Draft::past_marks`],
    /// [`Draft::past_cap`]). It is a patch of one change, `put`. Its revision is a refresh rather than history when
    /// `transient` (canvas #73, [`Boards::keep`]).
    pub fn put_item_marked(
        &mut self,
        session: &Id,
        board: &Id,
        item: HeldItem,
        transient: bool,
    ) -> Result<ItemWritten, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let id = item.id.clone();
        let mut draft = Draft::of(found, board);
        // A control and the item's actions meet the board's state as it is, at the place in the call of the value it
        // shows or of its `do`.
        draft.shows(&item).map_err(|(at, failure)| {
            Failure::values(vec![Problem::new(format!("item.{at}"), Some(&id), failure)])
        })?;
        let replaced = draft.put(item)?;
        if let Some((_, _, failure)) = draft.past_marks(&[(0, id.clone())]) {
            return Err(Failure::values(vec![Problem::new(
                "item.marks",
                Some(&id),
                failure,
            )]));
        }
        if let Some((_, _, past)) = draft.past_cap(&[(0, Brought::Item(id.clone()))]) {
            return Err(Failure::values(vec![Problem::new(
                format!("item.{}", past.at),
                Some(&id),
                past.failure,
            )]));
        }
        let (revision, _) = self.keep(session, board, draft, false, transient)?;
        Ok(ItemWritten {
            board: board.clone(),
            item: id,
            revision,
            replaced,
            cut: Vec::new(),
        })
    }

    /// Removes an item from the session's board, and from its layout, with any row or column it leaves empty.
    /// Removing one that is not there is no failure, and makes no revision; a sound item that anything of the board
    /// names stays ([`Draft::remove`]). It is a patch of one change, `remove`.
    pub fn remove_item(
        &mut self,
        session: &Id,
        board: &Id,
        item: &Id,
    ) -> Result<ItemRemoved, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let mut draft = Draft::of(found, board);
        let removed = draft.remove(item)?;
        let (revision, _) = self.keep(session, board, draft, false, false)?;
        Ok(ItemRemoved {
            board: board.clone(),
            item: item.clone(),
            revision,
            removed,
        })
    }

    /// Sets the layout of the session's board, or with none goes back to the default, one column. The layout's
    /// shape is checked ([`Node::check`]), every item it names must be on the board, and it must leave the board's
    /// expressions within their cap together ([`Draft::past_cap`]). The layout the board has already changes nothing,
    /// and makes no revision. It is a patch of one change, `layout`.
    pub fn set_layout(
        &mut self,
        session: &Id,
        board: &Id,
        layout: Option<Node>,
    ) -> Result<LayoutWritten, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let mut draft = Draft::of(found, board);
        draft.lay_out(layout)?;
        if let Some((_, _, past)) = draft.past_cap(&[(0, Brought::Layout)]) {
            return Err(past.failure);
        }
        let (revision, _) = self.keep(session, board, draft, false, false)?;
        Ok(LayoutWritten {
            board: board.clone(),
            revision,
        })
    }

    /// The values of the session's board's state now: every one, with where each of its clocks stands as the frame
    /// reads them ([`Boards::clock_time`]), or those `names` names, without the clocks. A name the board's document
    /// does not declare fails, with every such name asked for, each once. The request that names them names at most
    /// [`MAX_STATE_NAMES`], as it is read.
    pub fn state(&self, session: &Id, board: &Id, names: &[Id]) -> Result<StateRead, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        if names.is_empty() {
            return Ok(StateRead {
                board: board.clone(),
                state: found.values.clone(),
                clocks: found.clocks_now(self.clock_time()),
            });
        }
        let mut unknown: Vec<&Id> = Vec::new();
        let mut told: HashSet<&Id> = HashSet::new();
        for name in names {
            if !found.values.contains_key(name) && told.insert(name) {
                unknown.push(name);
            }
        }
        if !unknown.is_empty() {
            let listed: Vec<String> = unknown.iter().map(|name| format!("`{name}`")).collect();
            let message = match listed.as_slice() {
                [one] => format!("board `{board}` declares no {one} in its state"),
                many => format!(
                    "board `{board}` declares none of {} in its state",
                    many.join(", ")
                ),
            };
            return Err(Failure::new(
                Code::NoSuchState,
                message,
                format!(
                    "run `canvas state get {board}` for the names it declares; a name is declared in the document's \
                     `state`, with its starting value, by `canvas board apply` or a patch's `state` change"
                ),
            ));
        }
        Ok(StateRead {
            board: board.clone(),
            state: names
                .iter()
                .filter_map(|name| Some((name.clone(), found.values.get(name)?.clone())))
                .collect(),
            clocks: BTreeMap::new(),
        })
    }

    /// The instant at which a frame reads and moves every clock (canvas #89): the one its cues ran at, first in the
    /// frame ([`crate::clocks::run_cues`]). The answers to its calls, its snapshots, the window's draw, the stand-in's
    /// and the expressions of its actions so agree with the cues that ran: a read later in the frame, past the end of a
    /// loop whose wrap runs a cue that seeks, would otherwise say where the clock stands past the wrap, until the next
    /// frame's cues sought it. So do its moves: a play, a pause or a new declaration made there would start the clock
    /// again from past the wrap, and the cue would never run, and a change of tempo would carry it past the wrap. A
    /// clock moved in the frame reads as the move left it, and a board made in it starts its clocks then. Where the
    /// clocks stand is kept on disk as of it too, and a run of actions plays and stops its sounds at it
    /// ([`crate::actions::perform`]); every other sound keeps the time it is played at. Before any cues ran, as in a
    /// test that runs none, the time it is read.
    pub fn clock_time(&self) -> Instant {
        self.cued_at.unwrap_or_else(Instant::now)
    }

    /// Marks `now` as the instant the frame's cues run at, and so the one it reads and moves its clocks at
    /// ([`Boards::clock_time`]).
    pub fn cue_at(&mut self, now: Instant) {
        self.cued_at = Some(now);
    }

    /// Where the session's board's clock `clock` stands at `now`: none when the board or the clock is not there.
    pub fn clock_now(
        &self,
        session: &Id,
        board: &Id,
        clock: &Id,
        now: Instant,
    ) -> Option<ClockNow> {
        let found = self.find(session, board)?;
        Some(found.runs.get(clock)?.now(found.clocks.get(clock)?, now))
    }

    /// Seeks the session's board's clock `clock` to `seek`, when given, and then plays, pauses or flips it as
    /// `transport` says, when given, at `now`, as the request `clock` and a `clock` action do; and answers where it
    /// stands then. A clock its document does not declare fails, [`Code::NoSuchClock`]; so does a seek that is not a
    /// finite number within [`MAX_BEATS`](symbios_canvas_protocol::clock::MAX_BEATS) either side of 0, and a call with
    /// neither, [`Code::BadRequest`]. Where it stands then is kept on disk at the end of the frame, when it changed
    /// ([`keep_values`]); no revision is made, and no event.
    pub fn move_clock(
        &mut self,
        session: &Id,
        board: &Id,
        clock: &Id,
        seek: Option<f64>,
        transport: Option<Transport>,
        now: Instant,
    ) -> Result<ClockRead, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        if seek.is_none() && transport.is_none() {
            return Err(Failure::new(
                Code::BadRequest,
                "the request `clock` gives neither `transport` nor `seek`",
                format!(
                    "give `transport`, play, pause or toggle, or `seek`, a position in beats, or both: such as \
                         `canvas clock {board} {clock} play`"
                ),
            ));
        }
        if let Some(beats) = seek {
            check_beats("seek", beats).map_err(|failure| Failure {
                code: Code::BadRequest,
                ..failure
            })?;
        }
        let found = &mut self.boards[index];
        let (Some(declared), Some(run)) = (found.clocks.get(clock), found.runs.get_mut(clock))
        else {
            return Err(no_such_clock(
                &format!("the request on board `{board}`"),
                clock,
            ));
        };
        let mut moved = false;
        if let Some(beats) = seek {
            run.seek(beats, now);
            moved = true;
        }
        if let Some(transport) = transport {
            moved |= run.transport(transport, declared, now);
        }
        let stands = run.now(declared, now);
        if moved {
            debug!(
                "board {session}/{board}: the clock `{clock}` {} at beat {}",
                if stands.playing { "plays" } else { "stands" },
                stands.position
            );
            found.clocks_unsaved = true;
            // What was placed past where it stood is taken back, and placed again from where it stands now.
            self.settle_sounds(index, now);
        }
        Ok(ClockRead {
            board: board.clone(),
            clock: clock.clone(),
            now: stands,
        })
    }

    /// How often the session's board's clock `clock` was played, paused or sought: none when it is not there.
    pub fn clock_moves(&self, session: &Id, board: &Id, clock: &Id) -> Option<u64> {
        Some(self.find(session, board)?.runs.get(clock)?.moves())
    }

    /// Notes that the session's board's clock `clock` was just moved by its own cue `index`, the cue's place among
    /// its cues, which then does not run where the move left the clock ([`Run::landed`]).
    pub fn cue_moved_clock(&mut self, session: &Id, board: &Id, clock: &Id, index: usize) {
        if let Some(run) = self
            .position(session, board)
            .and_then(|at| self.boards[at].runs.get_mut(clock))
        {
            run.landed(index);
        }
    }

    /// The cues every playing clock of every board passed since they last ran, as of `now` ([`Run::due`]), each
    /// clock's with its board's session, its board and its name, the boards in their order and each board's clocks
    /// in the order of their names; clocks that passed none are left out.
    pub fn due_cues(&mut self, now: Instant) -> Vec<(Id, Id, Id, Due)> {
        let mut found = Vec::new();
        for board in &mut self.boards {
            for (name, clock) in &board.clocks.0 {
                let Some(run) = board.runs.get_mut(name) else {
                    continue;
                };
                let due = run.due(clock, now);
                if !due.cues.is_empty() || due.passed_over > 0 {
                    found.push((board.session.clone(), board.id.clone(), name.clone(), due));
                }
            }
        }
        found
    }

    /// When the first of the next cues of every playing clock of every board is due ([`Run::next_cue`]), or, on a
    /// board where sound is allowed, the first of the next passes whose plays are to be placed ahead on the sound
    /// device, [`LOOK_AHEAD`] before it comes ([`Run::next_placing`]), whichever comes first.
    pub fn next_cue(&self) -> Option<Instant> {
        self.boards
            .iter()
            .flat_map(|board| {
                let allowed = self.sounds.allowed(&board.session, &board.id);
                board.clocks.0.iter().filter_map(move |(name, clock)| {
                    let run = board.runs.get(name)?;
                    let placing = (allowed && cues_play_sound(clock))
                        .then(|| run.next_placing(clock, LOOK_AHEAD))
                        .flatten();
                    run.next_cue(clock).into_iter().chain(placing).min()
                })
            })
            .min()
    }

    /// Takes back what was placed ahead on the sound device for the clocks of the board at `index` whose timing
    /// changed, or which its document declares no more, and has not started by `now` ([`Sounds::settle`]).
    fn settle_sounds(&mut self, index: usize, now: Instant) {
        let found = &self.boards[index];
        self.sounds.settle(
            (&found.session, &found.id),
            |clock| found.runs.get(clock).map(Run::marks),
            now,
        );
    }

    /// The instant of the pass at `travel` of a cue of the session's board's clock `clock` in its `epoch`, at the
    /// clock's tempo now ([`Run::pass_instant`]); none when it is not known.
    pub fn pass_instant(
        &self,
        session: &Id,
        board: &Id,
        clock: &Id,
        epoch: u64,
        travel: f64,
    ) -> Option<Instant> {
        self.find(session, board)?
            .runs
            .get(clock)?
            .pass_instant(epoch, travel)
    }

    /// Places on the sound device, as of `now`, the plays of the cues that every playing clock of every board where
    /// sound is allowed passes within [`LOOK_AHEAD`], each at the instant of its beat ([`Run::ahead`],
    /// [`Sounds::place_in`]): a cue's actions that play a sound, or flip one that neither plays nor waits to, whose
    /// item is a sound item of the board (canvas #55). On a board that holds a play placed, or a pass whose play
    /// started, what its clocks' timing no longer holds is taken back first ([`Sounds::settle`]), and the passes the
    /// frames have run are forgotten. A board the person has not allowed sound on places nothing: its cues' plays run
    /// in their frames, and are refused there, as before. A board whose placed plays a stop or a changed item took back
    /// places its clocks' passes again from where they stand ([`Sounds::take_again`]).
    pub fn place_ahead(&mut self, now: Instant) {
        for (session, id) in self.sounds.take_again() {
            if let Some(board) = self
                .boards
                .iter_mut()
                .find(|board| board.session == session && board.id == id)
            {
                board.runs.values_mut().for_each(Run::place_again);
            }
        }
        for board in &mut self.boards {
            let (session, id) = (&board.session, &board.id);
            let runs = &board.runs;
            if self.sounds.holds(session, id) {
                self.sounds
                    .settle((session, id), |clock| runs.get(clock).map(Run::marks), now);
            }
            if !self.sounds.allowed(session, id) {
                continue;
            }
            for (name, clock) in &board.clocks.0 {
                let Some(run) = board.runs.get_mut(name) else {
                    continue;
                };
                if !cues_play_sound(clock) || !run.runs() {
                    continue;
                }
                self.sounds
                    .forget_run((session, id, name), run.epoch(), run.ran_to());
                let ahead = run.ahead(clock, name, now, LOOK_AHEAD);
                for (index, beat, travel, at) in ahead.cues {
                    let Some(cue) = clock.cues.get(index) else {
                        continue;
                    };
                    for (action, done) in cue.actions.iter().enumerate() {
                        let Action::Sound { item, transport } = done else {
                            continue;
                        };
                        if !plays_sound(done) {
                            continue;
                        }
                        let Some(held) = board.items.iter().find(|held| {
                            held.id == *item && matches!(held.content, HeldContent::Sound { .. })
                        }) else {
                            continue;
                        };
                        // A flip plays only a sound that neither plays nor waits to; else its frame flips it.
                        if *transport == SoundTransport::Toggle
                            && (self.sounds.sounding(session, id, item)
                                || self.sounds.placed_of(session, id, item))
                        {
                            continue;
                        }
                        let key = PlayKey {
                            session: session.clone(),
                            board: id.clone(),
                            clock: name.clone(),
                            epoch: ahead.marks.epoch,
                            cue: index,
                            travel,
                            action,
                        };
                        let placing = self.sounds.place_in(
                            (key, ahead.marks),
                            (held, &board.values),
                            at,
                            now,
                        );
                        if placing == Placing::Placed {
                            debug!(
                                "board {session}/{id}: the cue at beat {beat} of the clock `{name}` places `{item}` \
                                 {:.1} ms ahead",
                                at.saturating_duration_since(now).as_secs_f64() * 1000.0
                            );
                        }
                    }
                }
            }
        }
    }

    /// Takes `keys` as the keys `source` holds down on the session's board, by their names, as a pass of its page
    /// found them (canvas #97): the person's in the window, where `board` is the board in front, or none, and the
    /// stand-in's on its page of a board. The person holds keys on one board at a time, so that those of a board that
    /// went behind are let go. Any other source holds none.
    pub fn hold_keys(&mut self, source: Source, board: Option<(&Id, &Id)>, keys: Vec<String>) {
        let held = board
            .filter(|_| !keys.is_empty())
            .map(|(session, board)| (session.clone(), board.clone()));
        match source {
            Source::Person => {
                let next = held.map(|board| (board, keys));
                if self.held.person != next {
                    self.held.person = next;
                }
            }
            Source::StandIn => {
                let Some((session, board)) = board else {
                    return;
                };
                let of = (session.clone(), board.clone());
                match held {
                    Some(_) => {
                        self.held.stand_in.insert(of, keys);
                    }
                    None => {
                        self.held.stand_in.remove(&of);
                    }
                }
            }
            Source::Agent | Source::Clock => {}
        }
    }

    /// Takes where a key the person presses counts as held at once (canvas #99), as the window's pass found it: on
    /// the session's board, the one in front, whose page takes held keys now, with `full` where it is drawn in the
    /// full view; nowhere with `board` None, where no page takes them, or a widget has the keyboard, or Ctrl or Alt
    /// is down ([`crate::controls::Controls::hold_keys`]).
    pub fn keys_ahead(&mut self, board: Option<(&Id, &Id, bool)>) {
        let next = board.map(|(session, board, full)| ((session.clone(), board.clone()), full));
        if self.held.ahead != next {
            self.held.ahead = next;
        }
    }

    /// Takes the key named `key` as held by the person from now on, as the window's input says that it went down,
    /// before a pass has found it down (canvas #99): where the last pass took held keys ([`Boards::keys_ahead`]),
    /// and nowhere else. The next pass says what is held, as every pass does; this only lets what runs before it, a
    /// clock's cue first of all, read the key a frame sooner. Escape is left out in the full view, as a pass leaves
    /// it out.
    pub fn press_ahead(&mut self, key: &str) {
        let Some((of, full)) = &self.held.ahead else {
            return;
        };
        if *full && key == "Escape" {
            return;
        }
        match &mut self.held.person {
            Some((board, keys)) if board == of => {
                // In the order a pass gives them, so that the pass that finds the same keys changes nothing.
                if let Err(at) = keys.binary_search_by(|held| held.as_str().cmp(key)) {
                    keys.insert(at, key.to_owned());
                }
            }
            person => *person = Some((of.clone(), vec![key.to_owned()])),
        }
    }

    /// Takes the key named `key` as let go by the person, as the window's input says, before a pass has found it up
    /// (canvas #99).
    pub fn release_ahead(&mut self, key: &str) {
        let Some((_, keys)) = &mut self.held.person else {
            return;
        };
        keys.retain(|held| held != key);
        if keys.is_empty() {
            self.held.person = None;
        }
    }

    /// Lets go of every key the person holds, before a pass has found them up (canvas #99): the window lost the
    /// keyboard, or Ctrl or Alt went down, with which no key counts as held. With `closed` no key pressed counts as
    /// held either until the next pass says where they do, as with Ctrl or Alt down.
    pub fn let_go_ahead(&mut self, closed: bool) {
        if self.held.person.is_some() {
            self.held.person = None;
        }
        if closed && self.held.ahead.is_some() {
            self.held.ahead = None;
        }
    }

    /// Whether the key named `key` is held down on the session's board (canvas #97): by the person, in the window
    /// with the board in front, or by the stand-in on its page of the board, as the last pass of each found it, and
    /// for the person as the window's key events since then say ([`Boards::press_ahead`], canvas #99).
    pub fn key_held(&self, session: &Id, board: &Id, key: &str) -> bool {
        let holds = |keys: &[String]| keys.iter().any(|held| held == key);
        self.held
            .person
            .as_ref()
            .is_some_and(|((of_session, of_board), keys)| {
                of_session == session && of_board == board && holds(keys)
            })
            || self
                .held
                .stand_in
                .get(&(session.clone(), board.clone()))
                .is_some_and(|keys| holds(keys))
    }

    /// Whether a clock of the session's board runs: it plays, with a tempo ([`Run::runs`]).
    pub fn runs_a_clock(&self, session: &Id, board: &Id) -> bool {
        self.find(session, board)
            .is_some_and(|found| found.runs.values().any(Run::runs))
    }

    /// Sets values of the session's board's state, together or not at all, as [`Boards::with_values`] checks them.
    /// The values are kept on disk first, and the board takes them once they are there, so that values the disk
    /// cannot keep change nothing, and fail. Values set to what they are change nothing, and nothing is written.
    /// They make no revision. Answers whether a value changed.
    pub fn set_state(
        &mut self,
        session: &Id,
        board: &Id,
        values: &State,
    ) -> Result<StateWritten, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let next = self.with_values(index, values)?;
        let changed = next != self.boards[index].values;
        if changed {
            self.write_values(index, next)?;
        }
        Ok(StateWritten {
            board: board.clone(),
            changed,
        })
    }

    /// Sets values of the session's board that a control changed, which came from `source`, checked as the agent's are
    /// ([`Boards::with_values`]): together or not at all. They make no revision and mark no tab, and they are kept by
    /// marking the board's values unsaved, which the end of the frame writes ([`keep_values`]), at most every
    /// [`WRITE_EVERY`] while they keep changing. Every change the person makes comes here, and every change the
    /// stand-in makes in the person's place, so that what comes of one can say where it came from. Answers whether a
    /// value changed.
    pub fn operate(
        &mut self,
        source: Source,
        session: &Id,
        board: &Id,
        values: &State,
    ) -> Result<bool, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let next = self.with_values(index, values)?;
        let clocks_at = self.clock_time();
        let found = &mut self.boards[index];
        if next == found.values {
            return Ok(false);
        }
        debug!(
            "board {session}/{board}: {} changed {}",
            source.who(),
            values.keys().map(Id::as_str).collect::<Vec<_>>().join(", ")
        );
        found.values = next;
        found.unsaved = true;
        found.follow_tempo(clocks_at);
        self.settle_sounds(index, Instant::now());
        Ok(true)
    }

    /// Sets `values` in `next`, a copy of the session's board's values that a run of actions changes before the board
    /// takes it whole ([`Boards::take_values`]), checked as [`Boards::with_values`] checks them against the board's
    /// values: so that the actions of a run change one copy, and not each a copy of its own. Values that fail leave
    /// `next` as it was.
    pub fn change_values(
        &self,
        session: &Id,
        board: &Id,
        next: &mut State,
        values: &State,
    ) -> Result<(), Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        self.set_in(index, next, values)
    }

    /// Gives the session's board `next` as its values, which a run of actions set off by `source` changed from a copy
    /// of them ([`Boards::change_values`]), as [`Boards::operate`] gives it the values a control changed: they make no
    /// revision, and the end of the frame writes them. Answers whether a value changed.
    pub fn take_values(&mut self, source: Source, session: &Id, board: &Id, next: State) -> bool {
        let Some(index) = self.position(session, board) else {
            return false;
        };
        let clocks_at = self.clock_time();
        let found = &mut self.boards[index];
        if next == found.values {
            return false;
        }
        debug!(
            "board {session}/{board}: actions {} set off changed {}",
            source.who(),
            next.iter()
                .filter(|(name, value)| found.values.get(*name) != Some(value))
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        found.values = next;
        found.unsaved = true;
        found.follow_tempo(clocks_at);
        self.settle_sounds(index, Instant::now());
        true
    }

    /// The values of the board at `index` once `values` are set: each name must be one its latest document declares,
    /// and each value of the type of the name's starting value and within its caps. Values with problems fail with
    /// every problem found, each at its value's place ([`Failure::values`]); and values that would leave the board's
    /// text past [`MAX_STATE_BYTES`](symbios_canvas_protocol::MAX_STATE_BYTES) together fail with that, at
    /// `values`. The agent's values come here before they are written at once ([`Boards::set_state`]), and the values
    /// a control changes before they are kept by marking the board's values unsaved ([`Boards::operate`]).
    fn with_values(&self, index: usize, values: &State) -> Result<State, Failure> {
        let mut next = self.boards[index].values.clone();
        self.set_in(index, &mut next, values)?;
        Ok(next)
    }

    /// Sets `values` in `next`, values of the board at `index`, checked as [`Boards::with_values`] says; values that
    /// fail leave `next` as it was.
    fn set_in(&self, index: usize, next: &mut State, values: &State) -> Result<(), Failure> {
        let found = &self.boards[index];
        let mut problems = Vec::new();
        for (name, value) in values {
            let failure = match found.state.get(name) {
                None => Some(undeclared(&found.id, name)),
                Some(start) if start.type_of() != value.type_of() => {
                    Some(of_another_type(name, start.type_of(), value.type_of()))
                }
                Some(_) => value.check(name.as_str()).err(),
            };
            if let Some(failure) = failure {
                problems.push(Problem::new(format!("values.{name}"), None, failure));
            }
        }
        if !problems.is_empty() {
            return Err(Failure::values(problems));
        }
        let was: Vec<(&Id, Option<StateValue>)> = values
            .iter()
            .map(|(name, value)| (name, next.insert(name.clone(), value.clone())))
            .collect();
        if let Err(failure) = check_state_len(
            &format!("the values of board `{}` would hold", found.id),
            next.values(),
        ) {
            for (name, value) in was {
                match value {
                    Some(value) => next.insert(name.clone(), value),
                    None => next.remove(name),
                };
            }
            return Err(Failure::values(vec![Problem::new("values", None, failure)]));
        }
        Ok(())
    }

    /// Writes `values` to disk as the values of the board at `index`, and gives the board them once they are there:
    /// values the disk cannot keep change nothing, and fail.
    fn write_values(&mut self, index: usize, values: State) -> Result<(), Failure> {
        let found = &self.boards[index];
        if let Some(disk) = &self.disk {
            disk.save_values(&found.session, &found.id, &values)
                .map_err(|error| values_not_kept(&found.id, &error))?;
        }
        let clocks_at = self.clock_time();
        let board = &mut self.boards[index];
        board.values = values;
        board.unsaved = false;
        board.follow_tempo(clocks_at);
        self.settle_sounds(index, Instant::now());
        Ok(())
    }

    /// Whether a board's values wait to be kept on disk ([`Boards::save_values`]).
    pub fn has_unsaved(&self) -> bool {
        self.boards
            .iter()
            .any(|board| board.unsaved || board.clocks_unsaved)
    }

    /// Keeps on disk the values of every board whose values have changed since they were last kept, each board's in
    /// one file: what a frame changed is written once, however often it changed, and a board's values written less
    /// than [`WRITE_EVERY`] before `now` wait until then, so that the person's changes write them at most four times
    /// a second. Values the disk cannot keep stay in the board, are told of in the log, and are tried again
    /// [`RETRY_AFTER`] later, not before. The end of the frame wakes an idle canvas when values that wait are due
    /// ([`keep_values`]), and the canvas's end writes them whatever the wait.
    pub fn save_values(&mut self, now: Instant) {
        if self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        self.retry_at = None;
        if !self.write_unsaved(now, false) {
            self.retry_at = Some(now + RETRY_AFTER);
        }
    }

    /// Keeps on disk, as the canvas ends, the values of every board whose values wait to be kept, however long
    /// [`Boards::save_values`] would wait for a disk that failed or for the person's changes to settle: the last
    /// chance to keep them.
    pub fn save_at_exit(&mut self) {
        self.retry_at = None;
        self.write_unsaved(self.clock_time(), true);
    }

    /// Marks, as the canvas ends, where every clock that plays stands as waiting to be kept, so that it stands still
    /// there when the canvas starts again: the only time a clock that runs is written.
    pub fn stop_clocks(&mut self) {
        for board in &mut self.boards {
            if board.runs.values().any(|run| run.playing) {
                board.clocks_unsaved = true;
            }
        }
    }

    /// Writes the values of every board whose values wait to be kept and are due at `now`, each board's in one file,
    /// or every one at the canvas's `end`; and tells of those the disk cannot keep in the log, as tried again or, at
    /// the `end`, as lost. Whether every one written was kept.
    fn write_unsaved(&mut self, now: Instant, end: bool) -> bool {
        let Some(disk) = &self.disk else {
            for board in &mut self.boards {
                board.unsaved = false;
                board.clocks_unsaved = false;
            }
            return true;
        };
        let mut kept = true;
        let due = |board: &Board| {
            end || board
                .written
                .is_none_or(|written| now >= written + WRITE_EVERY)
        };
        for board in self
            .boards
            .iter_mut()
            .filter(|board| (board.unsaved || board.clocks_unsaved) && due(board))
        {
            board.written = Some(now);
            if board.clocks_unsaved {
                let positions: BTreeMap<Id, f64> = board
                    .clocks_now(now)
                    .into_iter()
                    .map(|(name, clock)| (name, clock.position))
                    .collect();
                match disk.save_clocks(&board.session, &board.id, &positions) {
                    Ok(()) => board.clocks_unsaved = false,
                    Err(error) => {
                        warn!(
                            "where the clocks of board {}/{} stand could not be kept on disk, {}: {error}",
                            board.session,
                            board.id,
                            if end {
                                "and is lost as the canvas ends"
                            } else {
                                "and is tried again"
                            }
                        );
                        kept = false;
                    }
                }
            }
            if !board.unsaved {
                continue;
            }
            match disk.save_values(&board.session, &board.id, &board.values) {
                Ok(()) => board.unsaved = false,
                Err(error) => {
                    let then = if end {
                        "and are lost as the canvas ends"
                    } else {
                        "and are tried again"
                    };
                    warn!(
                        "the values of board {}/{} could not be kept on disk, {then}: {error}",
                        board.session, board.id
                    );
                    kept = false;
                }
            }
        }
        kept
    }

    /// When the values that wait to be kept are next due to be written: those the disk could not keep when they are
    /// to be tried again, and otherwise the first of those the person's changes hold back ([`WRITE_EVERY`]).
    fn due(&self) -> Option<Instant> {
        self.retry_at.or_else(|| {
            self.boards
                .iter()
                .filter(|board| board.unsaved || board.clocks_unsaved)
                .filter_map(|board| Some(board.written? + WRITE_EVERY))
                .min()
        })
    }

    /// Wakes the canvas, through `waker`, when values that wait are due to be written ([`Boards::due`]), as an idle
    /// canvas draws no frame of its own: a thread sleeps until then. One at a time: none starts while one that wakes
    /// the canvas by then still sleeps, and the frame it wakes looks again.
    fn wake_when_due(&mut self, now: Instant, waker: &Waker) {
        let Some(at) = self.due() else {
            return;
        };
        if self
            .waking
            .is_some_and(|waking| waking > now && waking <= at)
        {
            return;
        }
        let wake = waker.clone();
        let spawned = thread::Builder::new()
            .name("values-due".into())
            .spawn(move || {
                thread::sleep(at.saturating_duration_since(Instant::now()));
                wake.wake();
            });
        match spawned {
            Ok(_) => self.waking = Some(at),
            Err(error) => warn!(
                "nothing wakes the canvas to keep the values that wait; the next call or input does: {error}"
            ),
        }
    }

    /// Removes the session's board, if it has one, with every revision of it on disk.
    pub fn remove(&mut self, session: &Id, board: &Id) -> Result<BoardRemoved, Failure> {
        let Some(index) = self.position(session, board) else {
            return Ok(BoardRemoved {
                board: board.clone(),
                removed: false,
            });
        };
        if let Some(disk) = &self.disk {
            disk.remove(session, board).map_err(|error| {
                Failure::new(
                    Code::Io,
                    format!("the canvas could not remove board `{board}` from disk: {error}"),
                    "the board is still there; the canvas's log may say more",
                )
            })?;
        }
        self.boards.remove(index);
        self.sounds.forget_board(session, board, Instant::now());
        // No key is held on a board that is gone (canvas #97).
        let gone = (session.clone(), board.clone());
        self.held.stand_in.remove(&gone);
        if self.held.person.as_ref().is_some_and(|(of, _)| *of == gone) {
            self.held.person = None;
        }
        if self.held.ahead.as_ref().is_some_and(|(of, _)| *of == gone) {
            self.held.ahead = None;
        }
        Ok(BoardRemoved {
            board: board.clone(),
            removed: true,
        })
    }

    /// Pins the session's board, or unpins it (canvas #33), as the person does in the window: a pinned board is never
    /// archived for being left unused ([`Boards::archive_unused`]). It is kept on disk before it holds: a disk that
    /// cannot keep it changes nothing, and fails. Whether it changed.
    pub fn pin(&mut self, session: &Id, board: &Id, pinned: bool) -> Result<bool, Failure> {
        self.shelve(session, board, |shelf| shelf.pinned = pinned)
    }

    /// Archives the session's board, or brings it back (canvas #33). An archived board keeps everything, its revisions,
    /// values, notes and feeds, and has no tab in the window; as no one sees it, its clocks pause and its sounds stop.
    /// One brought back is in use from then. Kept on disk as [`Boards::pin`] is. Whether it changed.
    pub fn archive(&mut self, session: &Id, board: &Id, archived: bool) -> Result<bool, Failure> {
        if !self.shelve(session, board, |shelf| shelf.archived = archived)? {
            return Ok(false);
        }
        let (now, clocks_at) = (Instant::now(), self.clock_time());
        if archived {
            let playing: Vec<Id> = self
                .find(session, board)
                .map(|found| {
                    found
                        .runs
                        .iter()
                        .filter(|(_, run)| run.playing)
                        .map(|(name, _)| name.clone())
                        .collect()
                })
                .unwrap_or_default();
            for clock in playing {
                // INTENTIONAL: the clock is the board's own, declared and running, so pausing it cannot fail.
                let _ = self.move_clock(
                    session,
                    board,
                    &clock,
                    None,
                    Some(Transport::Pause),
                    clocks_at,
                );
            }
            self.sounds.forget_board(session, board, now);
        } else if let Some(index) = self.position(session, board) {
            self.boards[index].used = SystemTime::now();
        }
        self.sounds.hush(session, board, archived);
        Ok(true)
    }

    /// Plays the boards' sounds with `sounds` from now on, such as through the sound device once it opened, each board
    /// the person archived hushed in it ([`Sounds::hush`]).
    pub fn use_sounds(&mut self, mut sounds: Sounds) {
        for board in self.boards.iter().filter(|board| board.shelf.archived) {
            sounds.hush(&board.session, &board.id, true);
        }
        self.sounds = sounds;
    }

    /// Changes where the person put the session's board with `change`, kept on disk first; whether it changed.
    fn shelve(
        &mut self,
        session: &Id,
        board: &Id,
        change: impl FnOnce(&mut Shelf),
    ) -> Result<bool, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let mut shelf = self.boards[index].shelf;
        change(&mut shelf);
        if shelf == self.boards[index].shelf {
            return Ok(false);
        }
        if let Some(disk) = &self.disk {
            disk.save_shelf(session, board, &shelf).map_err(|error| {
                Failure::new(
                    Code::Io,
                    format!("the canvas could not keep where board `{board}` is put: {error}"),
                    "check that the disk has room; the canvas's log may say more",
                )
            })?;
        }
        self.boards[index].shelf = shelf;
        Ok(true)
    }

    /// Archives each board left unused for longer than `after` (canvas #33), the time the person set, if any: one
    /// neither pinned, nor archived, nor `in_front`, whose last use is more than `after` before `now`. The board in
    /// front is in use now. A board whose last use is more than an hour past what its shelf keeps has it kept, best
    /// effort, so that a restart does not make an unused board of one in use. Answers the boards it archived.
    pub fn archive_unused(
        &mut self,
        after: Option<Duration>,
        in_front: Option<(&Id, &Id)>,
        now: SystemTime,
    ) -> Vec<(Id, Id)> {
        let mut unused = Vec::new();
        for board in &mut self.boards {
            if in_front.is_some_and(|(session, id)| board.session == *session && board.id == *id) {
                board.used = board.used.max(now);
            }
            let used = board
                .used
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
            if board
                .shelf
                .used
                .is_none_or(|kept| used - kept > USE_KEPT_EVERY.as_secs_f64())
            {
                let mut shelf = board.shelf;
                shelf.used = Some(used);
                match &self.disk {
                    Some(disk) => match disk.save_shelf(&board.session, &board.id, &shelf) {
                        Ok(()) => board.shelf = shelf,
                        Err(error) => debug!(
                            "board {}/{}: when it was last in use could not be kept, and is tried again later: {error}",
                            board.session, board.id
                        ),
                    },
                    None => board.shelf = shelf,
                }
            }
            let Some(after) = after else {
                continue;
            };
            if !board.shelf.pinned
                && !board.shelf.archived
                && now
                    .duration_since(board.used)
                    .is_ok_and(|unused| unused > after)
            {
                unused.push((board.session.clone(), board.id.clone()));
            }
        }
        unused.retain(|(session, board)| match self.archive(session, board, true) {
            Ok(changed) => changed,
            Err(failure) => {
                warn!(
                    "board {session}/{board} was left unused for longer than the person allows, and could not be \
                     archived: {}",
                    failure.message
                );
                false
            }
        });
        unused
    }

    /// Restores the session's board to its revision `from`, as the person does from its history in the window (canvas
    /// #32): that revision's document, read back from the disk, applied as a new revision as `board_apply` applies one,
    /// its values kept, and history, as the agent's are. Answers the new revision. A revision the disk no longer keeps
    /// fails, and so does a document the board can no longer take, each saying why; the latest changes nothing.
    pub fn restore(
        &mut self,
        session: &Id,
        board: &Id,
        from: u64,
    ) -> Result<BoardApplied, Failure> {
        let past = self.at_revision(session, board, from)?;
        let document = Document {
            title: past.title,
            items: past.items,
            layout: past.layout,
            state: past.state,
            keys: past.keys,
            when: past.when,
            clocks: past.clocks,
            tracks: past.tracks,
            transitions: past.transitions,
        };
        self.apply_marked(session, board, document, false, false)
    }

    /// The revisions of the session's board that are its history (canvas #32), oldest first: those the disk keeps
    /// before its latest, which its agent authored, but for a refresh a crash left until the collector deletes it
    /// ([`Disk::revisions`]), and its latest, a refresh or not; its latest alone for a board kept in memory only.
    pub fn history(&self, session: &Id, board: &Id) -> Vec<u64> {
        let Some(found) = self.find(session, board) else {
            return Vec::new();
        };
        let mut history: Vec<u64> = match &self.disk {
            Some(disk) => disk
                .revisions(session, board)
                .into_iter()
                .filter(|revision| *revision < found.revision)
                .collect(),
            None => Vec::new(),
        };
        history.push(found.revision);
        history
    }

    /// The session's board as its revision `revision` holds it, read back from the disk (canvas #32), as the person's
    /// history shows it; the latest as the board holds it.
    pub fn at_revision(&self, session: &Id, board: &Id, revision: u64) -> Result<Saved, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        if revision == found.revision {
            return Ok(found.saved());
        }
        self.read_revision(found, revision)
    }

    /// An earlier revision of `found`, read back from the disk: one the disk no longer keeps, or that does not read,
    /// fails, as [`Boards::get`] does.
    fn read_revision(&self, found: &Board, asked: u64) -> Result<Saved, Failure> {
        let board = &found.id;
        let read = match &self.disk {
            Some(disk) if asked < found.revision => disk.read(&found.session, board, asked),
            _ => Ok(None),
        };
        match read {
            Ok(Some(saved)) => Ok(saved),
            Ok(None) => Err(Failure::new(
                Code::NoSuchRevision,
                format!(
                    "board `{board}` no longer has revision {asked} on disk; its latest is {}",
                    found.revision
                ),
                format!("run `canvas board get {board}` for the latest"),
            )),
            Err(error) => Err(Failure::new(
                Code::Io,
                format!("revision {asked} of board `{board}` does not read: {error}"),
                format!("the latest revision reads as it is: run `canvas board get {board}`"),
            )),
        }
    }

    /// Writes a note by `by` on the session's board, with `text`, at `spot`, or answering the board's note `to`, whose
    /// place it takes (canvas #19). It is checked in this order: its own shape ([`check_note`]); the board; what it
    /// names, a `to` that names no note of the board ([`Code::NoSuchNote`]), an item the board lacks
    /// ([`Code::NoSuchItem`]), a point on an item that is no image or past its pixels, and an `at` on an item that is
    /// no scene or of a node its scene lacks ([`Code::BadContent`]); and
    /// last the board's cap of [`MAX_NOTES`] notes ([`Code::TooLarge`]), and of the numbers a note takes, up to
    /// [`LAST_NOTE`], which no board reaches by use. It takes the board's next number, and is kept
    /// on disk, with every note of the board, before the board takes it: one the disk cannot keep changes nothing, and
    /// fails. A note makes no revision. Answers the note as the board keeps it.
    pub fn add_note(
        &mut self,
        session: &Id,
        board: &Id,
        by: Source,
        text: String,
        spot: Spot,
        to: Option<u64>,
    ) -> Result<Note, Failure> {
        self.add_note_numbered(session, board, by, (text, spot, to), None)
    }

    /// Writes a note as [`Boards::add_note`] does, which keeps `event`, the number of its `note` event, for a note of
    /// the person's or the stand-in's ([`crate::notes::write`]).
    pub fn add_note_numbered(
        &mut self,
        session: &Id,
        board: &Id,
        by: Source,
        (text, spot, to): (String, Spot, Option<u64>),
        event: Option<u64>,
    ) -> Result<Note, Failure> {
        check_note(
            &text,
            NotePlace {
                item: spot.item.as_ref(),
                point: spot.point,
                at: spot.at,
                node: spot.node.as_ref(),
            },
            to,
        )?;
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let found = &self.boards[index];
        let spot = match to {
            Some(to) => found
                .notes
                .list
                .iter()
                .find(|note| note.note == to)
                .map(Note::spot)
                .ok_or_else(|| no_such_note(board, to))?,
            None => {
                if let Some(item) = &spot.item {
                    let held = found
                        .items
                        .iter()
                        .find(|held| held.id == *item)
                        .ok_or_else(|| no_such_item(board, item))?;
                    if let Some(point) = spot.point {
                        check_point(board, held, point)?;
                    }
                    if let Some(at) = spot.at {
                        check_at(board, held, at, spot.node.as_ref())?;
                    }
                }
                spot
            }
        };
        if found.notes.list.len() >= MAX_NOTES {
            return Err(Failure::new(
                Code::TooLarge,
                format!("board `{board}` holds {MAX_NOTES} notes, as many as a board keeps"),
                format!(
                    "remove a note of yours with `canvas note remove {board} <n>`, or ask the person to remove one \
                     of theirs in the window; `canvas note list {board}` lists them"
                ),
            ));
        }
        if found.notes.next > LAST_NOTE {
            return Err(Failure::new(
                Code::TooLarge,
                format!("board `{board}` has numbered {LAST_NOTE} notes, the most a board numbers"),
                "write further notes on a board of another id",
            ));
        }
        let notes = &mut self.boards[index].notes;
        let note = Note {
            note: notes.next,
            by,
            time: crate::events::now(),
            item: spot.item,
            point: spot.point,
            at: spot.at,
            node: spot.node,
            to,
            text,
            event,
        };
        notes.list.push(note.clone());
        notes.next += 1;
        if let Some(disk) = &self.disk
            && let Err(error) = disk.save_notes(session, board, notes)
        {
            notes.next -= 1;
            notes.list.pop();
            return Err(notes_not_kept(board, "the note", &error));
        }
        Ok(note)
    }

    /// Adds an entry by `by` with `spans` to the feed `item` of the session's board (canvas #45): the agent's line of a
    /// `say`, or a line the person or the stand-in sent in the feed's field, one plain span ([`crate::feeds::send`]).
    /// It is checked in this order: its own shape ([`check_say`]); the board; the item, one the board lacks
    /// ([`Code::NoSuchItem`]), and one that is no feed ([`Code::BadRequest`]); and the numbers an entry takes, up to
    /// [`LAST_NOTE`], which no feed reaches by use. It takes the feed's next number, and is kept on disk, with every
    /// entry of the board's feeds, before the board takes it: one the disk cannot keep changes nothing, and fails, and
    /// what it changed is taken back alone, without a copy of the feeds. A feed past
    /// [`MAX_FEED_ENTRIES`](symbios_canvas_protocol::MAX_FEED_ENTRIES) lets its oldest entry go, and a board past
    /// [`MAX_FEEDS_BYTES`](symbios_canvas_protocol::MAX_FEEDS_BYTES) its oldest, whichever feed holds them
    /// ([`crate::feeds::add`]), so that the file each entry writes anew stays small. An entry makes no revision.
    /// Answers its number.
    pub fn say(
        &mut self,
        session: &Id,
        board: &Id,
        item: &Id,
        by: Source,
        spans: Vec<Span>,
    ) -> Result<u64, Failure> {
        self.say_numbered(session, board, item, by, spans, None)
    }

    /// Adds an entry as [`Boards::say`] does, which keeps `event`, the number of its `chat` event, for a line of the
    /// person's or the stand-in's ([`crate::feeds::send`]).
    pub fn say_numbered(
        &mut self,
        session: &Id,
        board: &Id,
        item: &Id,
        by: Source,
        spans: Vec<Span>,
        event: Option<u64>,
    ) -> Result<u64, Failure> {
        check_say(&spans)?;
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let found = &self.boards[index];
        let held = found
            .items
            .iter()
            .find(|held| held.id == *item)
            .ok_or_else(|| no_such_item(board, item))?;
        if !matches!(held.content, HeldContent::Feed { .. }) {
            return Err(Failure::new(
                Code::BadRequest,
                format!(
                    "item `{item}` of board `{board}` is a {}, not a feed",
                    held.content.kind()
                ),
                "`say` adds to a feed: put an item of the kind `feed` on the board, or name one it has",
            ));
        }
        if found.feeds.get(item).map_or(1, |feed| feed.next) > LAST_NOTE {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "feed `{item}` of board `{board}` has numbered {LAST_NOTE} entries, the most a feed numbers"
                ),
                "write further lines in a feed of another id",
            ));
        }
        let feeds = &mut self.boards[index].feeds;
        let added = crate::feeds::add(feeds, item, by, spans, event);
        let entry = added.number;
        if let Some(disk) = &self.disk
            && let Err(error) = disk.save_feeds(session, board, feeds)
        {
            added.undo(feeds);
            return Err(Failure::new(
                Code::Io,
                format!("the canvas could not keep the line on board `{board}`: {error}"),
                "the board's feeds are as they were; check that the disk has room, and the canvas's log",
            ));
        }
        Ok(entry)
    }

    /// Picks Helpful, when `helpful`, or Not helpful for the session's board at its latest revision, as the pair in the
    /// window's tab bar and the stand-in's `rate` step do (canvas #20). Answers that revision when the pick is new,
    /// which is then the board's, and `None` when it is the board's pick at that revision already, which changes
    /// nothing. The pick is kept in memory only.
    pub fn rate(
        &mut self,
        session: &Id,
        board: &Id,
        helpful: bool,
    ) -> Result<Option<u64>, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let found = &mut self.boards[index];
        if found.rated == Some(helpful) {
            return Ok(None);
        }
        found.rated = Some(helpful);
        Ok(Some(found.revision))
    }

    /// Every note of the session's board, oldest first, as `note_list` answers them.
    pub fn note_list(&self, session: &Id, board: &Id) -> Result<NoteList, Failure> {
        let found = self
            .find(session, board)
            .ok_or_else(|| no_such_board(board))?;
        Ok(NoteList {
            board: board.clone(),
            notes: found.notes.list.iter().map(Note::wire).collect(),
        })
    }

    /// Removes the session's board's note `note`, for `by`: the person in the window removes any, and the agent only
    /// an agent's, as the person's words are theirs, and so are the stand-in's, which wrote in the person's place. A
    /// note that is not there is no failure. The notes left are kept on disk before the board lets the note go: a
    /// removal the disk cannot keep changes nothing, and fails. Its number is not given again.
    pub fn remove_note(
        &mut self,
        session: &Id,
        board: &Id,
        note: u64,
        by: Source,
    ) -> Result<NoteRemoved, Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let removed = |removed| NoteRemoved {
            board: board.clone(),
            note,
            removed,
        };
        let notes = &mut self.boards[index].notes;
        let Some(at) = notes.list.iter().position(|held| held.note == note) else {
            return Ok(removed(false));
        };
        let whose = notes.list[at].by;
        if by == Source::Agent && whose != Source::Agent {
            let written = match whose {
                Source::StandIn => "the stand-in's, written in the person's place",
                _ => "the person's",
            };
            return Err(Failure::new(
                Code::BadRequest,
                format!(
                    "note {note} of board `{board}` is {written}: the person's words are theirs, and only the \
                     person removes them, in the window"
                ),
                format!(
                    "answer it with a note of your own, with `canvas note add {board} --to {note}`"
                ),
            ));
        }
        let gone = notes.list.remove(at);
        if let Some(disk) = &self.disk
            && let Err(error) = disk.save_notes(session, board, notes)
        {
            notes.list.insert(at, gone);
            return Err(notes_not_kept(
                board,
                &format!("the removal of note {note}"),
                &error,
            ));
        }
        Ok(removed(true))
    }

    /// The session's board of that id.
    pub fn find(&self, session: &Id, board: &Id) -> Option<&Board> {
        self.boards.iter().find(|held| held.is(session, board))
    }

    fn position(&self, session: &Id, board: &Id) -> Option<usize> {
        self.boards.iter().position(|held| held.is(session, board))
    }

    /// Keeps `draft` of the session's board as its next revision, when it differs from the board, with the values
    /// its names leave ([`keep_or_start`]), each starting again when `reset`, or when the draft declared it no more
    /// or gave it another type on the way ([`Draft::done`]). Values past
    /// [`MAX_STATE_BYTES`](symbios_canvas_protocol::MAX_STATE_BYTES) of text together change nothing, and fail.
    ///
    /// Nothing changes until the disk keeps it, so that the window never shows what a restart would lose: values
    /// that change with a revision are written beside their place first ([`Disk::prepare_values`]), the revision
    /// next, and the values are moved into place last. Values or a revision the disk cannot write change nothing,
    /// and fail; only when the last step fails, which a disk that wrote both beside it hardly does, the board keeps
    /// the revision with its values waiting, written again a moment later ([`Boards::save_values`]) and when the
    /// canvas ends. A draft that is the board already makes no revision; values it starts again are kept on disk
    /// before the board takes them, as a `state_set`'s are. Answers the board's revision now, and whether the draft
    /// changed it. A draft that stands in for an item ([`Draft::stand_in`]) belongs to a patch with problems, and
    /// never comes here.
    ///
    /// A revision kept with `transient` is a refresh rather than history (canvas #73): it keeps its number, and the
    /// board's next revision, of either kind, takes its place on disk, the refresh deleted once that is kept
    /// ([`Disk::drop_revision`]), but for the board's first revision, which stays: a revision is written without
    /// waiting for the disk, so a power cut may take the newest with it, and a board made by a refresh then goes on
    /// from its first rather than from nothing. So the board's history holds what was authored, and its latest
    /// revision. A draft without `transient` that changes nothing keeps a refresh it meets as history
    /// ([`Boards::keep_as_history`]).
    fn keep(
        &mut self,
        session: &Id,
        board: &Id,
        draft: Draft<'_>,
        reset: bool,
        transient: bool,
    ) -> Result<(u64, bool), Failure> {
        let index = self
            .position(session, board)
            .ok_or_else(|| no_such_board(board))?;
        let (
            Document {
                title,
                items,
                layout,
                state,
                keys,
                when,
                clocks,
                tracks,
                transitions,
            },
            restarted,
        ) = draft.done();
        let found = &self.boards[index];
        let values = if restarted.is_empty() {
            keep_or_start(&state, &found.values, reset)
        } else {
            let held: State = found
                .values
                .iter()
                .filter(|(name, _)| !restarted.contains(*name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            keep_or_start(&state, &held, reset)
        };
        check_state_len(
            &format!("the values of board `{board}` would hold"),
            values.values(),
        )
        .map_err(|mut failure| {
            failure.hint = format!(
                "start them again from their starting values with `canvas board apply --reset-state`, or set the \
                 long values shorter with `canvas state set {board}` first"
            );
            failure
        })?;
        if title == found.title
            && items == found.items
            && layout == found.layout
            && state == found.state
            && keys == found.keys
            && when == found.when
            && clocks == found.clocks
            && tracks == found.tracks
            && transitions == found.transitions
        {
            let revision = found.revision;
            let changes_values = values != found.values;
            // The refresh is kept as history first, so that a disk that cannot keep it leaves the values as they were.
            if found.transient && !transient {
                self.keep_as_history(index)?;
            }
            if changes_values {
                self.write_values(index, values)?;
            }
            return Ok((revision, false));
        }
        // The refresh the new revision takes the place of, deleted once that is kept, unless it is the board's first.
        let replaced = found
            .transient
            .then_some(found.revision)
            .filter(|revision| *revision > 1);
        let changes_values = values != found.values;
        let now = Instant::now();
        let runs = carried(
            &found.clocks,
            &found.runs,
            &clocks,
            &values,
            self.clock_time(),
        );
        let clocks_unsaved = found.clocks_unsaved
            || runs.len() != found.runs.len()
            || runs.keys().any(|name| !found.runs.contains_key(name));
        let mut next = Board {
            session: found.session.clone(),
            id: found.id.clone(),
            made: found.made,
            title,
            revision: found.revision + 1,
            transient,
            layout,
            items,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
            values,
            runs,
            clocks_unsaved,
            unsaved: found.unsaved && !changes_values,
            written: found.written,
            // Its notes and feeds are carried over once the revision is kept, below: no revision holds them.
            notes: Notes::default(),
            feeds: Feeds::new(),
            // A pick of the pair is of the revision it was made at: the next one starts with none.
            rated: None,
            shelf: found.shelf,
            // A change is a use (canvas #33).
            used: SystemTime::now(),
        };
        if let Some(disk) = &self.disk {
            let prepared = if changes_values {
                Some(
                    disk.prepare_values(&next.session, &next.id, &next.values)
                        .map_err(|error| values_not_kept(&next.id, &error))?,
                )
            } else {
                None
            };
            // Values prepared for a revision the disk cannot keep are removed as they drop.
            disk.save(&next.saved())
                .map_err(|error| not_kept(&next, &error))?;
            if let Some(Err(error)) = prepared.map(|prepared| prepared.commit()) {
                warn!(
                    "board {}/{}: revision {} is kept, and its values could not be moved into place; they are tried \
                     again: {error}",
                    next.session, next.id, next.revision
                );
                next.unsaved = true;
                self.retry_at
                    .get_or_insert_with(|| Instant::now() + RETRY_AFTER);
            }
            if let Some(replaced) = replaced {
                disk.drop_revision(&next.session, &next.id, replaced);
            }
        }
        let revision = next.revision;
        next.notes = std::mem::take(&mut self.boards[index].notes);
        next.feeds = std::mem::take(&mut self.boards[index].feeds);
        self.boards[index] = next;
        self.settle_sounds(index, now);
        let kept = &self.boards[index];
        self.sounds.keep_board(session, board, &kept.items, now);
        self.sounds
            .follow_synths((session, board), kept.revision, &kept.items, &kept.values);
        Ok((revision, true))
    }

    /// Keeps the latest revision of the board at `index`, a refresh, as history (canvas #73): written again without
    /// the mark, in place of itself, so that the board's next revision no longer takes its place. A disk that cannot
    /// keep it leaves it a refresh, and fails.
    fn keep_as_history(&mut self, index: usize) -> Result<(), Failure> {
        let board = &mut self.boards[index];
        board.transient = false;
        if let Some(disk) = &self.disk
            && let Err(error) = disk.save(&board.saved())
        {
            board.transient = true;
            return Err(not_kept(board, &error));
        }
        Ok(())
    }

    /// Follows the synths of every board (canvas #65): each board whose revision, or a number its synths name, changed
    /// since it was last followed bakes their notes as they ask for them now ([`Sounds::follow_synths`]).
    pub fn follow_synths(&mut self) {
        for board in &self.boards {
            self.sounds.follow_synths(
                (&board.session, &board.id),
                board.revision,
                &board.items,
                &board.values,
            );
        }
    }

    /// How many sessions have boards.
    pub fn sessions(&self) -> u32 {
        let sessions: BTreeSet<&Id> = self.boards.iter().map(|board| &board.session).collect();
        u32::try_from(sessions.len()).unwrap_or(u32::MAX)
    }

    /// How many boards there are.
    pub fn count(&self) -> u32 {
        u32::try_from(self.boards.len()).unwrap_or(u32::MAX)
    }
}

/// Keeps on disk, at the end of a frame, the values of the boards whose values changed since they were last kept
/// ([`Boards::save_values`]): a frame in which none did costs a look at each board, and changes nothing. Values that
/// wait, for a disk that failed or for the person's changes to settle, wake the canvas, through `waker`, when they
/// are due ([`Boards::wake_when_due`]). In the frame the app ends in, every value that waits is written, the wait
/// passed over ([`Boards::save_at_exit`]), as the window's geometry is kept then, and so is where every clock that
/// plays stands ([`Boards::stop_clocks`]). Where a clock stands is kept the same way, at the end of the frame it was
/// paused or sought in.
pub fn keep_values(
    mut exits: MessageReader<AppExit>,
    mut boards: ResMut<Boards>,
    waker: Res<Waker>,
) {
    if exits.read().next().is_some() {
        boards.stop_clocks();
        if boards.has_unsaved() {
            boards.save_at_exit();
        }
        return;
    }
    if boards.has_unsaved() {
        // Where its clocks stand is kept as the frame read them (canvas #89).
        let now = boards.clock_time();
        boards.save_values(now);
        if boards.has_unsaved() {
            boards.wake_when_due(now, &waker);
        }
    }
}

/// The clocks of a board's next revision, which declares `clocks`, as of `now`, from those of the revision before it,
/// which declared `was` and ran as `runs`: a clock both declare keeps where it stands and whether it plays, the new
/// loop wrapping it from there when the clock changed ([`Run::redeclare`]); a clock only `clocks` declares stands at
/// 0, paused; and a clock it no longer declares goes. Each follows its tempo with the board's `values`.
fn carried(
    was: &Clocks,
    runs: &BTreeMap<Id, Run>,
    clocks: &Clocks,
    values: &State,
    now: Instant,
) -> BTreeMap<Id, Run> {
    clocks
        .0
        .iter()
        .map(|(name, clock)| {
            let tempo = clock.tempo_with(&|name| values.get(name));
            let run = match (runs.get(name), was.get(name)) {
                (Some(run), Some(before)) => {
                    let mut run = run.clone();
                    if before != clock {
                        run.redeclare(before, now);
                    }
                    run.retempo(tempo, now);
                    run
                }
                _ => Run::standing(0.0, tempo, now),
            };
            (name.clone(), run)
        })
        .collect()
}

/// A board's document as a board takes it, each part checked already: its title, its items, its layout, the names
/// of its state with their starting values, and what it does by itself, its keys and its whens.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// The title on the board's tab.
    pub title: String,
    /// Its items, in their order.
    pub items: Vec<HeldItem>,
    /// Its layout; `None` for the default, one column.
    pub layout: Option<Node>,
    /// The names of its state, each with its starting value.
    pub state: State,
    /// The keys it binds, each with its actions.
    pub keys: Keys,
    /// The values it follows, each with its actions.
    pub when: Vec<When>,
    /// The clocks it declares, by name.
    pub clocks: Clocks,
    /// The tracks it moves its properties with, each by a clock.
    pub tracks: Vec<Track>,
    /// The properties it eases to a new value as they change.
    pub transitions: Vec<Transition>,
}

/// A document of `title`, `items` and `layout` that declares no state, as tests apply it.
#[cfg(test)]
pub fn document(title: &str, items: Vec<HeldItem>, layout: Option<Node>) -> Document {
    Document {
        title: title.to_owned(),
        items,
        layout,
        state: State::new(),
        keys: Keys::default(),
        when: Vec::new(),
        clocks: Clocks::default(),
        tracks: Vec::new(),
        transitions: Vec::new(),
    }
}

/// A board's document while changes are made to it, before any is kept ([`Boards::keep`]): the changes of a patch,
/// one after another, or the one change of an `item_put`, an `item_remove`, a `layout_set` or a new title, each
/// meeting the board as those before it left it.
struct Draft<'b> {
    /// The board's id, for what a change's failure says.
    board: &'b Id,
    title: String,
    items: Vec<HeldItem>,
    layout: Option<Node>,
    /// The names of the board's state, each with its starting value.
    state: State,
    /// The keys the board binds, which no change of a patch changes.
    keys: Keys,
    /// The values the board follows, which no change of a patch changes.
    when: Vec<When>,
    /// The clocks the board declares, which no change of a patch changes either.
    clocks: Clocks,
    /// The tracks and the transitions of the board, which no change of a patch changes: a track or a transition
    /// whose target a patch takes away stays, and moves nothing until the target is back.
    tracks: Vec<Track>,
    transitions: Vec<Transition>,
    /// The items whose put in a patch had a problem, each with the kind it would have been: the changes after it are
    /// checked as if it had worked, so that its problem is not told again as theirs.
    stand_ins: Vec<(Id, &'static str)>,
    /// The ids of the items the draft has and of those it stands in for, so that each name a layout gives is looked
    /// up at once, however many items the board holds.
    names: HashSet<Id>,
    /// The items removed since the layout was last set, which leave it together when the draft is done
    /// ([`Draft::done`]), as taking each out on its own would cost a pass over the layout for every one.
    removed: HashSet<Id>,
    /// The names of the board's state that a change declared no more, or declared with a starting value of another
    /// type: each starts from its starting value when the draft still declares it at the end, whatever the changes
    /// after declared, as each change meets the board as those before it left it.
    restarted: BTreeSet<Id>,
}

impl<'b> Draft<'b> {
    /// A draft of the board `board` that holds `document`, to change.
    fn new(board: &'b Id, document: Document) -> Self {
        let Document {
            title,
            items,
            layout,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
        } = document;
        let names = items.iter().map(|item| item.id.clone()).collect();
        Self {
            board,
            title,
            items,
            layout,
            state,
            keys,
            when,
            clocks,
            tracks,
            transitions,
            stand_ins: Vec::new(),
            names,
            removed: HashSet::new(),
            restarted: BTreeSet::new(),
        }
    }

    /// The board as it is, to change.
    fn of(found: &Board, board: &'b Id) -> Self {
        Self::new(
            board,
            Document {
                title: found.title.clone(),
                items: found.items.clone(),
                layout: found.layout.clone(),
                state: found.state.clone(),
                keys: found.keys.clone(),
                when: found.when.clone(),
                clocks: found.clocks.clone(),
                tracks: found.tracks.clone(),
                transitions: found.transitions.clone(),
            },
        )
    }

    /// The board's document as the changes left it, the items they removed taken out of the layout with any row or
    /// column they leave empty; and the names of its state that start again ([`Draft::restarted`]).
    fn done(self) -> (Document, BTreeSet<Id>) {
        let layout = if self.removed.is_empty() {
            self.layout
        } else {
            self.layout
                .and_then(|layout| layout.without_items(&self.removed))
        };
        (
            Document {
                title: self.title,
                items: self.items,
                layout,
                state: self.state,
                keys: self.keys,
                when: self.when,
                clocks: self.clocks,
                tracks: self.tracks,
                transitions: self.transitions,
            },
            self.restarted,
        )
    }

    /// The kind of the item `id`, when the draft has it or stands in for it.
    fn kind_of(&self, id: &Id) -> Option<&'static str> {
        self.items
            .iter()
            .find(|held| held.id == *id)
            .map(|held| held.content.kind())
            .or_else(|| {
                self.stand_ins
                    .iter()
                    .find(|(stand_in, _)| stand_in == id)
                    .map(|(_, kind)| *kind)
            })
    }

    /// How many items the draft has, those it stands in for counted.
    fn count(&self) -> usize {
        self.items.len() + self.stand_ins.len()
    }

    /// How many scenes the draft has, those it stands in for counted.
    fn scenes(&self) -> usize {
        self.items
            .iter()
            .map(|held| held.content.kind())
            .chain(self.stand_ins.iter().map(|(_, kind)| *kind))
            .filter(|kind| *kind == "scene")
            .count()
    }

    /// Puts an item in place of the item of its id, which keeps its place, or at the end; a board that holds
    /// [`MAX_BOARD_ITEMS`] takes no new item, one that holds [`MAX_BOARD_SCENES`] scenes no new scene, and no scene
    /// that takes what its scenes cost together past their caps ([`board_costs_past`]), [`Code::TooLarge`], and an
    /// item of another kind takes the place of a sound item only once nothing of the board names the sound
    /// ([`Draft::names_sound`]), [`Code::BadDocument`] otherwise. Answers whether it replaced one.
    fn put(&mut self, item: HeldItem) -> Result<bool, Failure> {
        if !matches!(item.content, HeldContent::Sound { .. })
            && self.kind_of(&item.id) == Some("sound")
            && let Some(what) = self.names_sound(&item.id, false)
        {
            return Err(Failure::new(
                Code::BadDocument,
                format!(
                    "the change puts a {} as `{}`, in place of the sound item of that id, and {what} names it as a \
                     sound",
                    item.content.kind(),
                    item.id
                ),
                format!(
                    "take away what names the sound `{}` first, before this change in a patch, or apply the board's \
                     document without it; or give the {} another id",
                    item.id,
                    item.content.kind()
                ),
            ));
        }
        if matches!(item.content, HeldContent::Scene { .. })
            && self.kind_of(&item.id) != Some("scene")
            && self.scenes() >= MAX_BOARD_SCENES
        {
            return Err(board_scenes_failure());
        }
        if matches!(item.content, HeldContent::Scene { .. }) {
            let scenes = self
                .items
                .iter()
                .filter(|held| held.id != item.id)
                .chain(std::iter::once(&item))
                .filter_map(|held| match &held.content {
                    HeldContent::Scene { nodes, models, .. } => {
                        Some(((), nodes.as_slice(), models))
                    }
                    _ => None,
                });
            if let Some(((), failure)) = board_costs_past(scenes) {
                return Err(failure);
            }
        }
        self.stand_ins.retain(|(stand_in, _)| *stand_in != item.id);
        if let Some(held) = self.items.iter_mut().find(|held| held.id == item.id) {
            *held = item;
            return Ok(true);
        }
        self.room_for(&item.id)?;
        self.names.insert(item.id.clone());
        self.items.push(item);
        Ok(false)
    }

    /// Whether the draft has room for a put of the item `id`: one it has or stands in for takes that one's place,
    /// and a new one needs a board that holds fewer than [`MAX_BOARD_ITEMS`].
    fn room_for(&self, id: &Id) -> Result<(), Failure> {
        if self.count() < MAX_BOARD_ITEMS || self.kind_of(id).is_some() {
            return Ok(());
        }
        Err(Failure::new(
            Code::TooLarge,
            format!(
                "board `{}` holds {MAX_BOARD_ITEMS} items, the most a board holds",
                self.board
            ),
            "remove items it no longer needs, with `canvas item remove` or a `remove` before this change in a patch, \
             or put the rest on a board of their own",
        ))
    }

    /// Whether the board's state, as the draft has it, declares the value that `item` shows, when it is a control, of
    /// the control's type ([`Shows::check`]); every value its `do` names, of the type each action needs, and the type
    /// of each expression a `set` sets ([`check_uses`]); and every value its live properties' expressions read, of the
    /// types they need, each giving its property's type ([`live_failure`]), and none of those properties one a track of
    /// the board's document moves ([`Draft::tracked_live`]). The failure comes with its place in the
    /// item: `content.value`, `do`, `links.<name>` or `live.<property>`. A link's actions are checked as a `do`'s.
    /// Every clock it names, by an action, an expression or a transport control, must be one the board declares
    /// ([`item_clock_failure`]), with its place, such as `content.clock`; and every sound it names, by a `sound` action
    /// or a `sounding`, a sound item of the board as the put leaves it, itself among them ([`item_sound_failure`]).
    /// A change takes a sound item away, or puts another kind in its place, only once nothing names it
    /// ([`Draft::names_sound`]).
    fn shows(&self, item: &HeldItem) -> Result<(), (String, Failure)> {
        let declared = |name: &Id| self.state.get(name).map(StateValue::type_of);
        if let HeldContent::Control(control) = &item.content
            && let Some(y) = control.shows_y()
        {
            y.check(declared(y.name))
                .map_err(|failure| ("content.y_value".to_owned(), failure))?;
        }
        if let HeldContent::Control(control) = &item.content
            && let Some(shows) = control.shows()
        {
            shows
                .check(declared(shows.name))
                .map_err(|failure| ("content.value".to_owned(), failure))?;
        }
        for (place, shows) in scene_shows(&item.content) {
            shows
                .check(declared(shows.name))
                .map_err(|failure| (place, failure))?;
        }
        check_uses("do", &item.actions, declared).map_err(|failure| ("do".to_owned(), failure))?;
        for (at, actions) in item.lists().each() {
            check_uses(&at, actions, declared).map_err(|failure| (at.clone(), failure))?;
        }
        let types = |name: &Id| declared(name).map(Some);
        for (property, expression) in item.live.given() {
            if let Some(failure) = live_failure(property, expression, &types) {
                return Err((format!("live.{property}"), failure));
            }
        }
        if let Some(place) = self.tracked_named(item) {
            return Err((
                place.clone(),
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "a track of the board's document moves the field `{place}`, which names a value of the \
                         board's state, and a field a track moves names none"
                    ),
                    "give the field a number, or apply the board's document again without that track",
                ),
            ));
        }
        if let Some(property) = self.tracked_live(item) {
            return Err((
                format!("live.{property}"),
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "a track of the board's document moves the property `{property}`, and a property a track \
                         moves has no live expression"
                    ),
                    "leave the property out of `live`, or apply the board's document again without that track",
                ),
            ));
        }
        let control = match &item.content {
            HeldContent::Control(control) => Some(control),
            _ => None,
        };
        if let Some(failure) =
            item_clock_failure(&item.actions, item.lists(), &item.live, control, |clock| {
                self.clocks.has(clock)
            })
        {
            return Err(failure);
        }
        let is_sound = |id: &Id| {
            if *id == item.id {
                matches!(item.content, HeldContent::Sound { .. })
            } else {
                self.kind_of(id) == Some("sound")
            }
        };
        if let Some(failure) = item_sound_failure(&item.actions, item.lists(), &item.live, is_sound)
        {
            return Err(failure);
        }
        Ok(())
    }

    /// The first of `item`'s live properties that a track of the draft's document moves, if any: a property a track
    /// moves has no live expression, and a put that gives one is refused, as a document that gives both is
    /// ([`symbios_canvas_protocol::track_problems`]).
    fn tracked_live(&self, item: &HeldItem) -> Option<&'static str> {
        item.live
            .given()
            .into_iter()
            .map(|(property, _)| property)
            .find(|property| {
                self.tracks.iter().any(|track| {
                    track.property == *property
                        && matches!(track.target(), Some(Target::Item(id)) if id == item.id)
                })
            })
    }

    /// The place in the scene `item` of the first field that names a value of the board's state, and that a track of
    /// the draft's document moves, if any (canvas #56): a camera's field as `content.camera.yaw`, a node's as
    /// `content.nodes[0].move`. A field a track moves names none, and a put that gives one is refused, as a document
    /// that gives both is ([`symbios_canvas_protocol::track_problems`]).
    fn tracked_named(&self, item: &HeldItem) -> Option<String> {
        let scene = item.scene_of()?;
        let places = scene::node_places(scene.nodes);
        self.tracks.iter().find_map(|track| match track.target()? {
            Target::Item(id) if id == item.id => {
                let camera = scene.camera?;
                camera
                    .follows()
                    .iter()
                    .any(|(field, _)| {
                        field.place().split('[').next() == Some(track.property.as_str())
                    })
                    .then(|| format!("content.camera.{}", track.property))
            }
            Target::Shape { item: id, shape } if id == item.id => places
                .iter()
                .find(|(_, node)| node.id.as_ref() == Some(&shape))
                .filter(|(_, node)| node.names(&track.property))
                .map(|(place, _)| format!("{place}.{}", track.property)),
            _ => None,
        })
    }

    /// A node of `layout` given a live `shown` whose `shown` a track of the draft's document moves, by its id, if
    /// any: a layout that gives one is refused, as an item's put is ([`Draft::tracked_live`]).
    fn tracked_shown<'l>(&self, layout: &'l Node) -> Option<&'l Id> {
        self.tracks
            .iter()
            .filter(|track| track.property == "shown")
            .find_map(|track| match track.target()? {
                Target::Node(id) => layout
                    .with_id(&id)
                    .filter(|node| node.live.shown.is_some())
                    .and_then(|node| node.id.as_ref()),
                _ => None,
            })
    }

    /// Every value the board's actions, whens and items' live properties name, as the draft has them, each with what
    /// names it, as a failure says it: the actions of each item's `do` and links, of each key, and of each `when`, the
    /// values the expressions their `set`s set read, the value each `when` follows, and the values each item's live
    /// properties read. The layout's are the layout's ([`Draft::keeps_layout`]).
    fn used(&self) -> Vec<(String, Use<'_>)> {
        fn of(what: String, actions: &[symbios_canvas_protocol::Action]) -> Vec<(String, Use<'_>)> {
            actions
                .iter()
                .enumerate()
                .flat_map(|(index, action)| {
                    let what = format!("{what}[{index}]");
                    let seek = action.seek().into_iter().flat_map(|seek| {
                        seek.names().into_iter().map(|name| Use {
                            action: "clock",
                            at: "seek".to_owned(),
                            name,
                            needs: None,
                        })
                    });
                    let read: Vec<Use<'_>> = action
                        .expressions()
                        .into_iter()
                        .flat_map(|(set, expression)| {
                            expression.names().into_iter().map(move |name| Use {
                                action: "set",
                                at: format!("set.{set}"),
                                name,
                                needs: None,
                            })
                        })
                        .chain(seek)
                        .collect();
                    action
                        .uses()
                        .into_iter()
                        .chain(read)
                        .map(move |used| (what.clone(), used))
                })
                .collect()
        }
        let mut used = Vec::new();
        for held in &self.items {
            used.extend(of(
                format!("the `do` of the item `{}`, at do", held.id),
                &held.actions,
            ));
            for (name, actions) in &held.links.0 {
                used.extend(of(
                    format!(
                        "the link `{name}` of the item `{}`, at links.{name}",
                        held.id
                    ),
                    actions,
                ));
            }
            for (place, node) in held
                .scene_of()
                .map(|scene| scene::node_places(scene.nodes))
                .unwrap_or_default()
            {
                used.extend(of(
                    format!(
                        "the `do` of a node of the scene `{}`, at {place}.do",
                        held.id
                    ),
                    &node.actions,
                ));
            }
            for (property, expression) in held.live.given() {
                used.extend(expression.names().into_iter().map(|name| {
                    (
                        format!("the live `{property}` of the item `{}`", held.id),
                        Use {
                            action: "live",
                            at: format!("live.{property}"),
                            name,
                            needs: None,
                        },
                    )
                }));
            }
        }
        for (key, actions) in &self.keys.0 {
            used.extend(of(format!("the key `{key}`, at keys.{key}"), actions));
        }
        for (index, follows) in self.when.iter().enumerate() {
            used.push((
                format!("the `when` at when[{index}]"),
                Use {
                    action: "when",
                    at: "changes".to_owned(),
                    name: &follows.changes,
                    needs: None,
                },
            ));
            used.extend(of(
                format!("the `when` at when[{index}].do"),
                &follows.actions,
            ));
        }
        for (name, clock) in &self.clocks.0 {
            if let Some(tempo) = &clock.tempo {
                used.extend(tempo.names().into_iter().map(|read| {
                    (
                        format!("the tempo of the clock `{name}`, at clocks.{name}.tempo"),
                        Use {
                            action: "tempo",
                            at: "tempo".to_owned(),
                            name: read,
                            needs: None,
                        },
                    )
                }));
            }
            for (index, cue) in clock.cues.iter().enumerate() {
                used.extend(of(
                    format!("the cue at clocks.{name}.cues[{index}].do"),
                    &cue.actions,
                ));
            }
        }
        used
    }

    /// Stands in for the item of a put that had a problem, as the kind it would have been, so that the changes after
    /// it meet the board as if the put had worked: an item of its id the draft has makes room for it.
    fn stand_in(&mut self, id: &Id, kind: &'static str) {
        self.items.retain(|held| held.id != *id);
        self.stand_ins.retain(|(stand_in, _)| stand_in != id);
        self.stand_ins.push((id.clone(), kind));
        self.names.insert(id.clone());
    }

    /// Removes the item `id`, which leaves the layout, with any row or column it leaves empty, when the draft is done
    /// ([`Draft::done`]). Answers whether the draft had it: one it does not have is no failure. A sound item that
    /// anything of the board names stays, [`Code::BadDocument`] ([`Draft::names_sound`]), as a name of the state that
    /// anything uses stays declared ([`Draft::declare`]).
    fn remove(&mut self, id: &Id) -> Result<bool, Failure> {
        if self.kind_of(id) == Some("sound")
            && let Some(what) = self.names_sound(id, true)
        {
            return Err(Failure::new(
                Code::BadDocument,
                format!("the change removes the sound item `{id}`, and {what} names it"),
                format!(
                    "take away what names the sound `{id}` first, before this change in a patch, or apply the \
                     board's document without both"
                ),
            ));
        }
        let before = self.count();
        self.items.retain(|held| held.id != *id);
        self.stand_ins.retain(|(stand_in, _)| stand_in != id);
        self.names.remove(id);
        let removed = self.count() < before;
        if removed {
            self.removed.insert(id.clone());
        }
        Ok(removed)
    }

    /// What of the draft names the sound item `id`, as a failure says it, the item itself left out: an item's `do`, a
    /// link of it or a live property; a key's, a `when`'s or a cue's actions, by a `sound` action or a `sounding`; or
    /// the `shown` of a node of the layout as the changes before left it, but for the nodes that hold nothing other
    /// than the item when it is `leaving`, which go with it ([`layout_sounds_without`]). None when nothing does.
    fn names_sound(&self, id: &Id, leaving: bool) -> Option<String> {
        let named = |found: Vec<(String, &Id)>| {
            found
                .into_iter()
                .find(|(_, sound)| *sound == id)
                .map(|(at, _)| at)
        };
        for held in self.items.iter().filter(|held| held.id != *id) {
            if let Some(at) = named(item_sounds(&held.actions, held.lists(), &held.live)) {
                return Some(format!("the item `{}`, at {at},", held.id));
            }
        }
        for (key, actions) in &self.keys.0 {
            if let Some(at) = named(actions_sounds(actions)) {
                return Some(format!("the key `{key}`, at keys.{key}{at},"));
            }
        }
        for (index, follows) in self.when.iter().enumerate() {
            if let Some(at) = named(actions_sounds(&follows.actions)) {
                return Some(format!("the `when` at when[{index}].do{at}"));
            }
        }
        for (name, clock) in &self.clocks.0 {
            for (index, cue) in clock.cues.iter().enumerate() {
                if let Some(at) = named(actions_sounds(&cue.actions)) {
                    return Some(format!("the cue at clocks.{name}.cues[{index}].do{at}"));
                }
            }
        }
        let layout = self.layout.as_ref().filter(|layout| layout.has_shown())?;
        let left = if self.removed.is_empty() {
            Some(layout.clone())
        } else {
            layout.clone().without_items(&self.removed)
        }?;
        let found = if leaving {
            layout_sounds_without(&left, id)
        } else {
            layout_sounds(&left)
        };
        named(found).map(|place| format!("the live `shown` of the node at {place}"))
    }

    /// Gives the item that `set` names its new words and marks, once they are checked ([`ItemSet::check`]): the
    /// board must have the item, and an item given `alt` or marks must be an image ([`check_marks_kind`]).
    fn set(&mut self, set: &ItemSet) -> Result<(), Failure> {
        set.check()?;
        let board = self.board;
        let kind = self.kind_of(&set.item).ok_or_else(|| {
            Failure::new(
                Code::NoSuchItem,
                format!("board `{board}` has no item `{}`", set.item),
                format!(
                    "put it on the board first, before this change in a patch or with `canvas item put`; `canvas \
                     board get {board}` lists the board's items"
                ),
            )
        })?;
        if set.alt.is_some() && kind != "image" {
            return Err(Failure::new(
                Code::BadDocument,
                format!(
                    "`alt` is for an image, and the item `{}` is a {kind}",
                    set.item
                ),
                "leave `alt` out of the `set`, or set it on an image",
            ));
        }
        if let Some(Some(marks)) = &set.marks {
            check_marks_kind(kind, marks)?;
        }
        // An item stood in for has nothing to change.
        let Some(held) = self.items.iter_mut().find(|held| held.id == set.item) else {
            return Ok(());
        };
        if let Some(title) = &set.title {
            held.title.clone_from(title);
        }
        if let Some(caption) = &set.caption {
            held.caption.clone_from(caption);
        }
        if let (Some(alt), HeldContent::Image { alt: words, .. }) = (&set.alt, &mut held.content) {
            words.clone_from(alt);
        }
        if let Some(mark) = set.mark {
            held.mark = mark.unwrap_or_default();
        }
        if let Some(marks) = &set.marks {
            held.marks = marks.clone().unwrap_or_default();
        }
        Ok(())
    }

    /// Sets the layout, or with none goes back to the default, one column. Its shape is checked ([`Node::check`]),
    /// every item it names must be on the board, each `pages` node must turn on a number the board's state declares
    /// ([`Node::check_pages`]), and each node's `shown` read values it declares, of the types it needs
    /// ([`Node::check_shown`]); and no node a track's `shown` moves may give a live `shown` ([`Draft::tracked_shown`]).
    fn lay_out(&mut self, layout: Option<Node>) -> Result<(), Failure> {
        if let Some(layout) = &layout {
            layout.check()?;
            if let Some(missing) = layout
                .items()
                .into_iter()
                .find(|id| !self.names.contains(*id))
            {
                let board = self.board;
                return Err(Failure::new(
                    Code::BadLayout,
                    format!(
                        "the layout names the item `{missing}`, which board `{board}` does not have"
                    ),
                    format!(
                        "put that item on the board first, or leave it out of the layout; `canvas board get {board}` \
                         lists the board's items"
                    ),
                ));
            }
            layout.check_pages(|name| self.state.get(name).map(StateValue::type_of))?;
            layout.check_shown(|name| self.state.get(name).map(StateValue::type_of))?;
            if let Some((_, clock)) = layout
                .shown_clocks()
                .into_iter()
                .find(|(_, clock)| !self.clocks.has(clock))
            {
                return Err(no_such_clock("the layout", clock));
            }
            if let Some((_, sound)) = layout_sounds(layout)
                .into_iter()
                .find(|(_, sound)| self.kind_of(sound) != Some("sound"))
            {
                return Err(no_such_sound("the layout", sound));
            }
            if let Some(node) = self.tracked_shown(layout) {
                return Err(Failure::new(
                    Code::BadLayout,
                    format!(
                        "the layout gives the node `{node}` a live `shown`, and a track of the board's document \
                         moves its `shown`: a property a track moves has no live expression"
                    ),
                    "leave `shown` out of the node's `live`, or apply the board's document again without that track",
                ));
            }
        }
        // The new layout names only items the draft has now, among them one a change before it removed and put
        // again, which stays in it.
        self.removed.clear();
        self.layout = layout;
        Ok(())
    }

    /// Sets the title on the board's tab, once it is checked ([`check_label`]).
    fn retitle(&mut self, title: &str) -> Result<(), Failure> {
        check_label("title", title)?;
        title.clone_into(&mut self.title);
        Ok(())
    }

    /// Declares names of the board's state, each with its starting value, or with none declares a name no more, once
    /// the change is checked ([`check_state_change`]): the board's state holds at most [`MAX_STATE_NAMES`] names
    /// after it, their starting values at most
    /// [`MAX_STATE_BYTES`](symbios_canvas_protocol::MAX_STATE_BYTES) of text together. A name the board does not
    /// declare, declared no more, is no failure. A name it declares, declared no more or with a starting value of
    /// another type, starts again ([`Draft::restarted`]); a name a control on the board shows cannot be declared no
    /// more, nor given a starting value of another type than the control shows, while the control is there; nor can
    /// a name a `pages` node of the layout turns on, given another type than a number, while the layout turns on it;
    /// nor can a name an action, a `when` or a live property of an item or of a node reads, given another type.
    fn declare(&mut self, names: &BTreeMap<Id, Option<StateValue>>) -> Result<(), Failure> {
        check_state_change(names)?;
        self.keeps_layout(names)?;
        for (what, used) in self.used() {
            let Some(start) = names.get(used.name) else {
                continue;
            };
            match start {
                None if self.state.contains_key(used.name) => {
                    return Err(named_by(&what, &used, None));
                }
                Some(start)
                    if self
                        .state
                        .get(used.name)
                        .is_some_and(|before| before.type_of() != start.type_of()) =>
                {
                    return Err(named_by(&what, &used, Some(start.type_of())));
                }
                _ => {}
            }
        }
        for held in &self.items {
            let shown = match &held.content {
                HeldContent::Control(control) => control
                    .shows()
                    .into_iter()
                    .chain(control.shows_y())
                    .collect(),
                content => scene_shows(content)
                    .into_iter()
                    .map(|(_, shows)| shows)
                    .collect::<Vec<_>>(),
            };
            for shows in shown {
                match names.get(shows.name) {
                    Some(None) if self.state.contains_key(shows.name) => {
                        return Err(shown_by(&held.id, shows, None));
                    }
                    Some(Some(start)) if start.type_of() != shows.needs => {
                        return Err(shown_by(&held.id, shows, Some(start.type_of())));
                    }
                    _ => {}
                }
            }
        }
        let added = names
            .iter()
            .filter(|(name, start)| start.is_some() && !self.state.contains_key(*name))
            .count();
        let gone = names
            .iter()
            .filter(|(name, start)| start.is_none() && self.state.contains_key(*name))
            .count();
        let after = self.state.len() + added - gone;
        if after > MAX_STATE_NAMES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "board `{}` would declare {after} names in its state, past the {MAX_STATE_NAMES} a board's state \
                     holds",
                    self.board
                ),
                "declare names no more with null in a `state` change, before the change that adds names",
            ));
        }
        let declared = self
            .state
            .iter()
            .filter(|(name, _)| !names.contains_key(*name))
            .map(|(_, start)| start)
            .chain(names.values().flatten());
        check_state_len(
            &format!("the starting values of board `{}` would hold", self.board),
            declared,
        )?;
        for (name, start) in names {
            let before = match start {
                Some(start) => self.state.insert(name.clone(), start.clone()),
                None => self.state.remove(name),
            };
            if before.is_some_and(|before| {
                start
                    .as_ref()
                    .is_none_or(|start| start.type_of() != before.type_of())
            }) {
                self.restarted.insert(name.clone());
            }
        }
        Ok(())
    }
}

/// What a change brought to a draft that holds expressions ([`Draft::past_cap`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Brought {
    /// The item a put put, by its id.
    Item(Id),
    /// The layout.
    Layout,
}

impl Draft<'_> {
    /// The expression that takes the board's expressions past
    /// [`MAX_BOARD_EXPRESSION_NODES`](symbios_canvas_protocol::MAX_BOARD_EXPRESSION_NODES) together as the draft
    /// leaves the board ([`past_board_cap`]), with the change that brought it and its item, none for the layout. Those
    /// of what `brought` names, each with the change that brought it, are counted after all the others, in the order
    /// of their changes, so that what is told is something the changes brought: an item that is still on the board, or
    /// the layout, without the items the changes removed. None while they keep within the cap, or when the changes
    /// brought nothing that holds an expression, so a board past the cap already, which no change could make, can
    /// still have items removed.
    fn past_cap(&self, brought: &[(usize, Brought)]) -> Option<(usize, Option<&Id>, PastCap)> {
        if brought.is_empty() {
            return None;
        }
        let layout_brought = brought.iter().any(|(_, what)| *what == Brought::Layout);
        let items_brought: HashSet<&Id> = brought
            .iter()
            .filter_map(|(_, what)| match what {
                Brought::Item(id) => Some(id),
                Brought::Layout => None,
            })
            .collect();
        // Only a layout with a node's `shown` can lose an expression to the items removed: no other is copied.
        let left;
        let layout = match &self.layout {
            Some(layout) if !self.removed.is_empty() && layout.has_shown() => {
                left = layout.clone().without_items(&self.removed);
                left.as_ref()
            }
            layout => layout.as_ref(),
        };
        let mut kept: Vec<Holder<'_>> = self
            .items
            .iter()
            .filter(|held| !items_brought.contains(&held.id))
            .map(|held| Holder::Item(&held.actions, held.lists(), &held.live))
            .collect();
        if !layout_brought && let Some(layout) = layout {
            kept.push(Holder::Layout(layout));
        }
        if self.keys.0.len() <= MAX_KEYS {
            kept.extend(
                self.keys
                    .0
                    .iter()
                    .map(|(_, actions)| Holder::Actions(actions)),
            );
        }
        if self.when.len() <= MAX_WHENS {
            kept.extend(
                self.when
                    .iter()
                    .map(|follows| Holder::Actions(&follows.actions)),
            );
        }
        if self.clocks.0.len() <= MAX_CLOCKS {
            kept.extend(self.clocks.0.iter().map(|(_, clock)| Holder::Clock(clock)));
        }
        let before = kept.iter().map(|holder| holder.nodes()).sum();
        let by_id: HashMap<&Id, &HeldItem> =
            self.items.iter().map(|held| (&held.id, held)).collect();
        let mut holders = Vec::new();
        let mut whose = Vec::new();
        for (index, what) in brought {
            match what {
                Brought::Item(id) => {
                    if let Some(&held) = by_id.get(id) {
                        holders.push(Holder::Item(&held.actions, held.lists(), &held.live));
                        whose.push((*index, Some(&held.id)));
                    }
                }
                Brought::Layout => {
                    if let Some(layout) = layout {
                        holders.push(Holder::Layout(layout));
                        whose.push((*index, None));
                    }
                }
            }
        }
        let past = past_board_cap(before, &holders)?;
        let (index, item) = whose[past.holder];
        Some((index, item, past))
    }

    /// The item that takes the board's images' marks past
    /// [`MAX_BOARD_MARKS`](symbios_canvas_protocol::MAX_BOARD_MARKS) together as the draft leaves the board
    /// ([`past_board_marks`]), with the change that gave it its marks. Those of the items `marked` names, each with the
    /// last change that gave its marks, a put or a `set`, are counted after all the others, in the order of their
    /// changes, so that what is told is something the changes brought: an item that is still on the board. None while
    /// they keep within the cap, or when the changes gave no item marks, so a board past the cap already can still
    /// have marks taken away. A layout brings none.
    fn past_marks<'a>(&'a self, marked: &[(usize, Id)]) -> Option<(usize, &'a Id, Failure)> {
        if marked.is_empty() {
            return None;
        }
        let named: HashSet<&Id> = marked.iter().map(|(_, id)| id).collect();
        let before = self
            .items
            .iter()
            .filter(|held| !named.contains(&held.id))
            .map(|held| held.marks.len())
            .sum();
        let by_id: HashMap<&Id, &HeldItem> =
            self.items.iter().map(|held| (&held.id, held)).collect();
        let (whose, counts): (Vec<(usize, &Id)>, Vec<usize>) = marked
            .iter()
            .filter_map(|(index, id)| {
                let held = by_id.get(id)?;
                Some(((*index, &held.id), held.marks.len()))
            })
            .unzip();
        let (past, failure) = past_board_marks(before, &counts)?;
        let (index, item) = whose[past];
        Some((index, item, failure))
    }

    /// Whether a `state` change leaves every name the layout's `pages` nodes turn on declared, a number, and every
    /// name its nodes' `shown` read declared, of its type: the layout as the changes before it left it, without the
    /// items they removed, which takes out a node they emptied.
    fn keeps_layout(&self, names: &BTreeMap<Id, Option<StateValue>>) -> Result<(), Failure> {
        let touches = |name: &Id| {
            names.get(name).is_some_and(|start| {
                start
                    .as_ref()
                    .is_none_or(|start| start.type_of() != StateType::Number)
            })
        };
        let retypes = |name: &Id| {
            names.get(name).is_some_and(|start| {
                self.state.get(name).is_some_and(|before| {
                    start
                        .as_ref()
                        .is_none_or(|start| start.type_of() != before.type_of())
                })
            })
        };
        let Some(layout) = &self.layout else {
            return Ok(());
        };
        let pages = layout.page_names().into_iter().any(touches);
        let shown = layout.has_shown()
            && layout
                .shown_names()
                .into_iter()
                .any(|(_, name)| retypes(name));
        if !pages && !shown {
            return Ok(());
        }
        // Only now, as it costs a copy of the layout and a place for each node: one whose items a change before
        // removed may have lost the `pages` node.
        let left = if self.removed.is_empty() {
            Some(layout.clone())
        } else {
            layout.clone().without_items(&self.removed)
        };
        let Some(left) = left else {
            return Ok(());
        };
        if let Some((place, name)) = left
            .pages_names()
            .into_iter()
            .find(|(_, name)| touches(name))
        {
            return Err(turned_on(
                &place,
                name,
                names[name].as_ref().map(StateValue::type_of),
            ));
        }
        if let Some((place, name)) = left
            .shown_names()
            .into_iter()
            .find(|(_, name)| retypes(name))
        {
            return Err(read_by_node(
                &place,
                name,
                names[name].as_ref().map(StateValue::type_of),
            ));
        }
        Ok(())
    }
}

/// The failure for a `state` change that declares a name no more, when `given` is `None`, or gives it a starting value
/// of another type, `given`, while the `shown` of the layout's node at `place` reads it.
fn read_by_node(place: &str, name: &Id, given: Option<StateType>) -> Failure {
    let message = match given {
        None => format!(
            "the change declares `{name}` no more, and the `shown` of the node at {place} reads it"
        ),
        Some(given) => format!(
            "the change makes `{name}` {}, and the `shown` of the node at {place} reads it as it is: a name an \
             expression reads keeps its type",
            given.a_value()
        ),
    };
    Failure::new(
        Code::BadDocument,
        message,
        format!(
            "set a layout whose nodes' `shown` read another value, or none, before this change; or keep `{name}` \
             declared, of its type"
        ),
    )
}

/// The failure for a `state` change that declares a name no more, when `given` is `None`, or gives it a starting value
/// of the type `given`, while the `pages` node at `place` of the layout turns on it.
fn turned_on(place: &str, name: &Id, given: Option<StateType>) -> Failure {
    let (message, hint) = match given {
        None => (
            format!(
                "the change declares `{name}` no more, and the pages node at {place} turns on it"
            ),
            format!(
                "set a layout whose pages turn on another value, or none, before this change; or keep `{name}` \
                 declared"
            ),
        ),
        Some(given) => (
            format!(
                "the change makes `{name}` {}, and the pages node at {place} turns on it, which is a number",
                given.a_value()
            ),
            format!(
                "give `{name}` a starting value that is a number, or set a layout whose pages turn on another value, \
                 before this change"
            ),
        ),
    };
    Failure::new(Code::BadDocument, message, hint)
}

/// The failure for a `state` change that declares a name no more, when `given` is `None`, or gives it a starting value
/// of another type, `given`, while `what`, an action, a `when` or a live property of the board, names it as `used`
/// says.
fn named_by(what: &str, used: &Use<'_>, given: Option<StateType>) -> Failure {
    let name = used.name;
    let (message, hint) = match given {
        None => (
            format!("the change declares `{name}` no more, and {what} names it"),
            format!(
                "apply the board's document without the action, the `when` or the live property that names `{name}`, \
                 or keep `{name}` declared"
            ),
        ),
        Some(given) => (
            format!(
                "the change makes `{name}` {}, and {what} names it as it is: a name an action, a `when` or a live \
                 property names keeps its type",
                given.a_value()
            ),
            format!(
                "keep `{name}` of its type, or apply the board's document without the action, the `when` or the live \
                 property that names it"
            ),
        ),
    };
    Failure::new(Code::BadDocument, message, hint)
}

/// The values of the board's state the camera and the nodes of `content` name, when it is a scene, or its synth's
/// numbers, when it is a sound (canvas #65), each with the place of the field that names it in its item, such as
/// `content.camera.yaw` (canvas #22), `content.nodes[0].move[1]` (canvas #56) or `content.synth.note`.
fn scene_shows(content: &HeldContent) -> Vec<(String, Shows<'_>)> {
    match content {
        HeldContent::Sound {
            synth: Some(synth), ..
        } => symbios_canvas_protocol::synth_shows(synth),
        HeldContent::Scene {
            camera: Some(camera),
            nodes,
            ..
        } => {
            let mut shows = camera.shows();
            shows.extend(scene::nodes_shows(nodes));
            shows
        }
        HeldContent::Scene { nodes, .. } => scene::nodes_shows(nodes),
        _ => Vec::new(),
    }
}

/// The failure for a `state` change that declares a name no more, when `given` is `None`, or gives it a starting value
/// of the type `given`, while the control `item` shows it as `shows` says, or the camera of the scene `item` follows
/// it.
fn shown_by(item: &Id, shows: Shows<'_>, given: Option<StateType>) -> Failure {
    let Shows { kind, name, needs } = shows;
    let (what, verb, noun) = if kind == "scene" {
        (
            format!("the camera of the scene `{item}`"),
            "follows",
            "scene",
        )
    } else if kind == "node" {
        (format!("a node of the scene `{item}`"), "follows", "scene")
    } else if kind == "sound" {
        (
            format!("the synth of the sound `{item}`"),
            "follows",
            "sound",
        )
    } else {
        (format!("the {kind} control `{item}`"), "shows", "control")
    };
    let (message, hint) = match given {
        None => (
            format!("the change declares `{name}` no more, and {what} {verb} it"),
            format!(
                "remove the {noun} `{item}`, or put it on another value, before this change; or keep `{name}` \
                 declared"
            ),
        ),
        Some(given) => (
            format!(
                "the change makes `{name}` {}, and {what} {verb} {}",
                given.a_value(),
                needs.a_value()
            ),
            format!(
                "give `{name}` a starting value of the {noun}'s type, or remove the {noun} `{item}`, or put it on \
                 another value, before this change"
            ),
        ),
    };
    Failure::new(Code::BadDocument, message, hint)
}

/// The failure for a patch that reached its board without what the socket's thread keeps for each change, as `amiss`
/// says: a bug.
fn not_kept_for(amiss: String) -> Failure {
    Failure::new(
        Code::Internal,
        format!("a patch reached its board {amiss}"),
        "this is a bug in the canvas: report it with the command",
    )
}

/// The failure for a name a `state_set` gives that the board's document does not declare.
fn undeclared(board: &Id, name: &Id) -> Failure {
    Failure::new(
        Code::NoSuchState,
        format!("board `{board}` declares no `{name}` in its state"),
        format!(
            "declare it in the document's `state`, with its starting value, by `canvas board apply` or a patch's \
             `state` change; `canvas state get {board}` lists the names the board declares"
        ),
    )
}

/// The failure for a value of the type `given` that a `state_set` gives the name `name`, of the type `declared`.
fn of_another_type(name: &Id, declared: StateType, given: StateType) -> Failure {
    let wanted = match declared {
        StateType::Number => "a number",
        StateType::Bool => "true or false",
        StateType::Text => "a string",
    };
    Failure::new(
        Code::BadDocument,
        format!(
            "`{name}` is {}, and this value is {}",
            declared.a_value(),
            given.a_value()
        ),
        format!(
            "set `{name}` to {wanted}: a name keeps the type of the starting value its document declares, and a \
             document that declares it with another starting value changes its type"
        ),
    )
}

/// The failure for a board the session does not have, though another session may.
pub fn no_such_board(board: &Id) -> Failure {
    Failure::new(
        Code::NoSuchBoard,
        format!("the session has no board `{board}`"),
        "run `canvas board list` for the session's boards",
    )
}

/// The failure for a note `to` answers that the board does not have.
fn no_such_note(board: &Id, to: u64) -> Failure {
    Failure::new(
        Code::NoSuchNote,
        format!("board `{board}` has no note {to}"),
        format!("`canvas note list {board}` lists the board's notes with their numbers"),
    )
}

/// The failure for an item a note names that the board does not have.
fn no_such_item(board: &Id, item: &Id) -> Failure {
    Failure::new(
        Code::NoSuchItem,
        format!("board `{board}` has no item `{item}`"),
        format!("`canvas board get {board}` lists the board's items"),
    )
}

/// Checks that `point` is a pixel of `held`, an image item of `board`, as a note at a point must be.
fn check_point(board: &Id, held: &HeldItem, [x, y]: [u32; 2]) -> Result<(), Failure> {
    let item = &held.id;
    match &held.content {
        HeldContent::Image { width, height, .. } if x < *width && y < *height => Ok(()),
        HeldContent::Image { width, height, .. } => Err(Failure::new(
            Code::BadContent,
            format!(
                "point [{x}, {y}] is past the pixels of item `{item}` of board `{board}`, an image of {width} by \
                 {height} pixels"
            ),
            format!(
                "give a pixel from [0, 0] to [{}, {}], counted from the image's top left in its own pixels, or leave \
                 `--point` out for a note on the whole item",
                width.saturating_sub(1),
                height.saturating_sub(1)
            ),
        )),
        other => Err(Failure::new(
            Code::BadContent,
            format!(
                "item `{item}` of board `{board}` is a {}, and a note's `point` is a pixel of an image",
                other.kind()
            ),
            "leave `--point` out for a note on the whole item",
        )),
    }
}

/// Checks a note's `at` on `held` (canvas #23): it is a point of a scene, each of its numbers at most
/// [`scene::MAX_SCENE_NUMBER`] in magnitude, as a node's `move` is held, and the node it names, if any, is one of that
/// scene's nodes, so that the note's pin has a space to stand in when it is written. A point past those numbers would
/// stand nowhere the view can show: one past 32-bit floats' range gives the GPU no number, and its pin would never
/// show. A node taken away later leaves the note on the item ([`crate::shown`]), as an image's note past its pixels
/// is.
fn check_at(board: &Id, held: &HeldItem, at: [f64; 3], node: Option<&Id>) -> Result<(), Failure> {
    let item = &held.id;
    if let Some(number) = at
        .iter()
        .find(|number| !number.is_finite() || number.abs() > scene::MAX_SCENE_NUMBER)
    {
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "a note's `at` holds {number}, and a point of a scene is at most 1,000,000 in magnitude on each axis"
            ),
            "give the point in metres, in the space of `node` or of the scene, as a `send` event's `at` or `point` \
             gives one",
        ));
    }
    let HeldContent::Scene { nodes, .. } = &held.content else {
        let kind = held.content.kind();
        let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
            "an"
        } else {
            "a"
        };
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "item `{item}` of board `{board}` is {article} {kind}, and a note's `at` is a point of a scene"
            ),
            "leave `--at` and `--node` out for a note on the whole item, or give `--point` for a pixel of an image",
        ));
    };
    let Some(node) = node else {
        return Ok(());
    };
    let mut found = false;
    scene::walk_nodes(nodes, &mut |seen| found |= seen.id.as_ref() == Some(node));
    if found {
        return Ok(());
    }
    Err(Failure::new(
        Code::BadContent,
        format!(
            "scene `{item}` of board `{board}` has no node `{node}`, the node a note's `at` is in"
        ),
        format!(
            "name a node the scene has, as `canvas board get {board}` shows it, or leave `--node` out for a point in \
             the scene's own space"
        ),
    ))
}

/// Gives each feed among `items`, as a board's answer holds them, the count of entries its feed holds now in `feeds`.
fn counted(items: &mut [HeldItem], feeds: &Feeds) {
    for held in items {
        if let HeldContent::Feed { entries, .. } = &mut held.content {
            let count = feeds.get(&held.id).map_or(0, |feed| feed.entries.len());
            *entries = Some(u64::try_from(count).unwrap_or(u64::MAX));
        }
    }
}

/// The failure for notes the disk could not keep, as `what`, a note written or removed, left them.
fn notes_not_kept(board: &Id, what: &str, error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!("the canvas could not keep {what} of board `{board}` on disk: {error}"),
        "the board's notes are as they were; check that the disk has room, and the canvas's log",
    )
}

/// The failure for values of a board's state the disk could not keep.
fn values_not_kept(board: &Id, error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!("the canvas could not keep the values of board `{board}` on disk: {error}"),
        "the board and its state are as they were before the change; check that the disk has room, and the canvas's \
         log",
    )
}

/// The failure for a revision the disk could not keep.
fn not_kept(board: &Board, error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!(
            "the canvas could not keep revision {} of board `{}` on disk: {error}",
            board.revision, board.id
        ),
        "the board is as it was before the change; check that the disk has room, and the canvas's log",
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;
    use crate::control::tests::TestDir;
    use serde_json::json;
    use symbios_canvas_protocol::{
        Content, ImageFormat, Item, MAX_FEED_ENTRIES, MAX_FEEDS_BYTES, MAX_LABEL_BYTES,
        MAX_STATE_TEXT_BYTES,
    };

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_board_is_made_once_and_a_new_title_is_its_next_revision() {
        let mut boards = Boards::default();

        let made = boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        let again = boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        let renamed = boards.make(&id("s1"), &id("plan"), "The plan, v2").unwrap();

        assert_eq!((made.revision, made.created), (1, true));
        assert_eq!(
            (again.revision, again.created),
            (1, false),
            "the same title changes nothing"
        );
        assert_eq!((renamed.revision, renamed.created), (2, false));
        assert_eq!(
            boards.find(&id("s1"), &id("plan")).unwrap().title,
            "The plan, v2"
        );
    }

    #[test]
    fn a_key_pressed_ahead_of_a_pass_is_held_where_the_last_pass_took_keys_and_as_a_pass_would_find_it()
     {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("game"), "Game").unwrap();
        boards.make(&id("s1"), &id("notes"), "Notes").unwrap();
        let held = |boards: &Boards, key: &str| boards.key_held(&id("s1"), &id("game"), key);

        // No pass has said that a page takes held keys.
        boards.press_ahead("W");
        assert!(!held(&boards, "W"));

        boards.keys_ahead(Some((&id("s1"), &id("game"), false)));
        boards.press_ahead("W");
        boards.press_ahead("A");
        boards.press_ahead("W");
        assert!(held(&boards, "W") && held(&boards, "A") && !held(&boards, "D"));
        assert!(
            !boards.key_held(&id("s1"), &id("notes"), "W"),
            "on the board in front alone"
        );
        // The pass that finds the same keys, in its order, changes nothing; one that finds others is right.
        let (s1, game) = (id("s1"), id("game"));
        assert_eq!(
            boards.held.person,
            Some((
                (s1.clone(), game.clone()),
                vec!["A".to_owned(), "W".to_owned()]
            ))
        );
        boards.hold_keys(Source::Person, Some((&s1, &game)), vec!["A".into()]);
        assert!(held(&boards, "A") && !held(&boards, "W"));
        boards.release_ahead("A");
        boards.release_ahead("A");
        assert!(!held(&boards, "A"));
        assert_eq!(
            boards.held.person, None,
            "as a pass that finds no key leaves it"
        );

        // Escape in the full view is the canvas's.
        boards.press_ahead("Escape");
        assert!(held(&boards, "Escape"));
        boards.release_ahead("Escape");
        boards.keys_ahead(Some((&s1, &game, true)));
        boards.press_ahead("Escape");
        boards.press_ahead("W");
        assert!(!held(&boards, "Escape") && held(&boards, "W"));

        // Another board comes to the front: a key pressed counts there, and those of the board behind are let go.
        boards.keys_ahead(Some((&s1, &id("notes"), false)));
        boards.press_ahead("D");
        assert!(!held(&boards, "W") && !held(&boards, "D"));
        assert!(boards.key_held(&s1, &id("notes"), "D"));

        // Let go of at once; and with the page closed no key counts until a pass opens it.
        boards.let_go_ahead(false);
        assert!(!boards.key_held(&s1, &id("notes"), "D"));
        boards.press_ahead("D");
        assert!(boards.key_held(&s1, &id("notes"), "D"));
        boards.let_go_ahead(true);
        boards.press_ahead("D");
        assert!(!boards.key_held(&s1, &id("notes"), "D"));

        // A board that is removed takes no key any more.
        boards.keys_ahead(Some((&s1, &game, false)));
        boards.remove(&s1, &game).unwrap();
        boards.press_ahead("W");
        assert_eq!(boards.held.person, None);
        assert_eq!(boards.held.ahead, None);
    }

    #[test]
    fn two_sessions_keep_boards_of_one_id_side_by_side() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        boards.make(&id("s2"), &id("plan"), "Road layout").unwrap();
        boards.make(&id("s1"), &id("notes"), "Notes").unwrap();

        let removed_by_s2 = boards.remove(&id("s2"), &id("notes")).unwrap();

        assert!(!removed_by_s2.removed, "s2 has no board `notes`");
        let own: Vec<(String, String)> = boards
            .list(Some(&id("s1")))
            .boards
            .into_iter()
            .map(|board| (board.board.to_string(), board.title))
            .collect();
        assert_eq!(
            own,
            [
                ("plan".to_owned(), "The plan".to_owned()),
                ("notes".to_owned(), "Notes".to_owned())
            ]
        );
        let all: Vec<(String, String)> = boards
            .list(None)
            .boards
            .into_iter()
            .map(|board| (board.session.to_string(), board.board.to_string()))
            .collect();
        assert_eq!(
            all,
            [
                ("s1".to_owned(), "plan".to_owned()),
                ("s2".to_owned(), "plan".to_owned()),
                ("s1".to_owned(), "notes".to_owned())
            ]
        );
        assert_eq!((boards.sessions(), boards.count()), (2, 3));
        assert_eq!(
            boards.get(&id("s2"), &id("plan"), None).unwrap().title,
            "Road layout"
        );
    }

    #[test]
    fn a_board_reads_at_its_latest_revision_and_says_which_others_it_lacks() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        boards.make(&id("s1"), &id("plan"), "The plan, v2").unwrap();

        let latest = boards.get(&id("s1"), &id("plan"), None).unwrap();
        let asked = boards.get(&id("s1"), &id("plan"), Some(2)).unwrap();
        let past = boards.get(&id("s1"), &id("plan"), Some(1)).unwrap_err();
        let future = boards.get(&id("s1"), &id("plan"), Some(3)).unwrap_err();
        let zero = boards.get(&id("s1"), &id("plan"), Some(0)).unwrap_err();
        let missing = boards.get(&id("s1"), &id("plans"), None).unwrap_err();

        assert_eq!(
            (latest.revision, latest.layout, latest.items),
            (2, None, vec![])
        );
        assert_eq!(asked.revision, 2);
        assert_eq!(
            past.code,
            Code::NoSuchRevision,
            "boards in memory only keep no others"
        );
        assert!(
            past.message.contains("no longer has revision 1"),
            "{}",
            past.message
        );
        assert_eq!(future.code, Code::NoSuchRevision);
        assert!(future.message.contains("latest is 2"), "{}", future.message);
        assert_eq!(zero.code, Code::NoSuchRevision);
        assert!(zero.message.contains("start at 1"), "{}", zero.message);
        assert_eq!(missing, no_such_board(&id("plans")));
    }

    fn held(item: &str, text: &str) -> HeldItem {
        HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: HeldContent::Text {
                hash: crate::store::content_hash(text.as_bytes()),
                size: text.len() as u64,
            },
        }
    }

    #[test]
    fn an_item_is_put_at_the_end_replaced_in_place_and_only_a_change_makes_a_revision() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();

        let first = boards
            .put_item(&id("s1"), &id("plan"), held("intro", "a"))
            .unwrap();
        boards
            .put_item(&id("s1"), &id("plan"), held("notes", "b"))
            .unwrap();
        let same = boards
            .put_item(&id("s1"), &id("plan"), held("intro", "a"))
            .unwrap();
        let changed = boards
            .put_item(&id("s1"), &id("plan"), held("intro", "c"))
            .unwrap();

        assert_eq!((first.revision, first.replaced), (2, false));
        assert_eq!((same.revision, same.replaced), (3, true));
        assert_eq!((changed.revision, changed.replaced), (4, true));
        let board = boards.get(&id("s1"), &id("plan"), None).unwrap();
        let order: Vec<&str> = board.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            order,
            ["intro", "notes"],
            "the replaced item keeps its place"
        );
        assert_eq!(board.items[0], held("intro", "c"));
    }

    #[test]
    fn removing_an_item_takes_it_out_of_the_layout_and_one_not_there_changes_nothing() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        for item in ["before", "after"] {
            boards
                .put_item(&id("s1"), &id("plan"), held(item, item))
                .unwrap();
        }
        boards.boards[0].layout = Some(
            serde_json::from_value(
                serde_json::json!({"row": [{"item": "before"}, {"item": "after"}]}),
            )
            .unwrap(),
        );

        let removed = boards
            .remove_item(&id("s1"), &id("plan"), &id("before"))
            .unwrap();
        let again = boards
            .remove_item(&id("s1"), &id("plan"), &id("before"))
            .unwrap();

        assert_eq!((removed.revision, removed.removed), (4, true));
        assert_eq!((again.revision, again.removed), (4, false));
        let board = boards.get(&id("s1"), &id("plan"), None).unwrap();
        assert_eq!(
            serde_json::to_value(board.layout).unwrap(),
            serde_json::json!({"row": [{"item": "after"}]})
        );
    }

    fn layout(wire: serde_json::Value) -> Node {
        serde_json::from_value(wire).unwrap()
    }

    #[test]
    fn a_layout_is_a_revision_the_same_one_changes_nothing_and_none_is_the_default_again() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        for item in ["before", "after"] {
            boards
                .put_item(&id("s1"), &id("plan"), held(item, item))
                .unwrap();
        }
        let two_up = layout(serde_json::json!({"row": [{"item": "before"}, {"item": "after"}]}));

        let set = boards
            .set_layout(&id("s1"), &id("plan"), Some(two_up.clone()))
            .unwrap();
        let same = boards
            .set_layout(&id("s1"), &id("plan"), Some(two_up.clone()))
            .unwrap();
        let shown = boards.get(&id("s1"), &id("plan"), None).unwrap();
        let default = boards.set_layout(&id("s1"), &id("plan"), None).unwrap();
        let default_again = boards.set_layout(&id("s1"), &id("plan"), None).unwrap();

        assert_eq!(set.revision, 4);
        assert_eq!(
            same.revision, 4,
            "the layout it has already changes nothing"
        );
        assert_eq!(shown.layout, Some(two_up));
        assert_eq!((default.revision, default_again.revision), (5, 5));
        assert_eq!(boards.find(&id("s1"), &id("plan")).unwrap().layout, None);
    }

    #[test]
    fn a_layout_naming_an_item_the_board_lacks_or_of_a_bad_shape_is_refused_and_changes_nothing() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        boards
            .put_item(&id("s1"), &id("plan"), held("intro", "a"))
            .unwrap();

        let unknown = boards
            .set_layout(
                &id("s1"),
                &id("plan"),
                Some(layout(
                    serde_json::json!({"column": [{"item": "intro"}, {"item": "figure"}]}),
                )),
            )
            .unwrap_err();
        let empty = boards
            .set_layout(
                &id("s1"),
                &id("plan"),
                Some(layout(
                    serde_json::json!({"column": [{"item": "intro"}, {"row": []}]}),
                )),
            )
            .unwrap_err();
        let elsewhere = boards
            .set_layout(
                &id("s2"),
                &id("plan"),
                Some(layout(serde_json::json!({"item": "intro"}))),
            )
            .unwrap_err();

        assert_eq!(unknown.code, Code::BadLayout);
        assert!(
            unknown.message.contains("`figure`") && unknown.hint.contains("canvas board get plan"),
            "{unknown:?}"
        );
        assert_eq!(empty.code, Code::BadLayout);
        assert_eq!(elsewhere, no_such_board(&id("plan")));
        let board = boards.find(&id("s1"), &id("plan")).unwrap();
        assert_eq!((board.revision, &board.layout), (2, &None));
    }

    #[test]
    fn an_item_reaches_only_a_board_of_the_session_it_comes_from() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();

        let put = boards
            .put_item(&id("s2"), &id("plan"), held("intro", "a"))
            .unwrap_err();
        let removed = boards
            .remove_item(&id("s2"), &id("plan"), &id("intro"))
            .unwrap_err();

        assert_eq!(put, no_such_board(&id("plan")));
        assert_eq!(removed, no_such_board(&id("plan")));
        assert_eq!(boards.find(&id("s1"), &id("plan")).unwrap().revision, 1);
    }

    #[test]
    fn a_full_board_takes_no_new_item_but_its_items_can_still_be_replaced() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        for number in 0..MAX_BOARD_ITEMS {
            boards
                .put_item(&id("s1"), &id("plan"), held(&format!("i{number}"), "a"))
                .unwrap();
        }

        let refused = boards
            .put_item(&id("s1"), &id("plan"), held("one-more", "a"))
            .unwrap_err();
        let replaced = boards
            .put_item(&id("s1"), &id("plan"), held("i0", "b"))
            .unwrap();

        assert_eq!(refused.code, Code::TooLarge);
        assert!(
            refused.message.contains("holds 1000 items"),
            "{}",
            refused.message
        );
        assert!(replaced.replaced);
        assert_eq!(
            boards.find(&id("s1"), &id("plan")).unwrap().items.len(),
            MAX_BOARD_ITEMS
        );
    }

    /// A scene item `item` of one box, held as the canvas holds it.
    fn held_scene(item: &str) -> HeldItem {
        HeldItem {
            content: HeldContent::Scene {
                nodes: vec![symbios_canvas_protocol::SceneNode::new(
                    symbios_canvas_protocol::NodeGeometry::Box([1.0; 3]),
                )],
                camera: None,
                orbit: None,
                size: None,
                background: None,
                ground: None,
                ambient: None,
                tonemapping: None,
                models: Default::default(),
                bounds: Some([[-0.5; 3], [0.5; 3]]),
            },
            ..held(item, "a")
        }
    }

    #[test]
    fn a_board_of_sixteen_scenes_takes_no_new_scene_by_a_put_or_a_patch_but_they_can_still_be_replaced()
     {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        boards
            .put_item(&id("s1"), &id("plan"), held("words", "a"))
            .unwrap();
        for number in 0..MAX_BOARD_SCENES {
            boards
                .put_item(&id("s1"), &id("plan"), held_scene(&format!("v{number}")))
                .unwrap();
        }
        let refused = boards
            .put_item(&id("s1"), &id("plan"), held_scene("one-more"))
            .unwrap_err();
        assert_eq!(refused, board_scenes_failure());
        assert_eq!(refused.code, Code::TooLarge);
        // A text in place of a scene is refused too, and a scene in place of a scene is not.
        assert_eq!(
            boards
                .put_item(&id("s1"), &id("plan"), held_scene("words"))
                .unwrap_err(),
            board_scenes_failure()
        );
        assert!(
            boards
                .put_item(&id("s1"), &id("plan"), held_scene("v0"))
                .unwrap()
                .replaced
        );
        // A patch that takes a scene away first has room for one more, and one that brings two has not.
        let scene_put = |item: &str| {
            Change::Put(Item {
                content: serde_json::from_value(
                    serde_json::json!({"kind": "scene", "nodes": [{"box": [1, 1, 1]}]}),
                )
                .unwrap(),
                ..match put(item) {
                    Change::Put(item) => item,
                    _ => unreachable!("a put"),
                }
            })
        };
        let changes = [
            Change::Remove(id("v1")),
            scene_put("new-a"),
            scene_put("new-b"),
        ];
        let kept = vec![
            Ok(None),
            Ok(Some(held_scene("new-a"))),
            Ok(Some(held_scene("new-b"))),
        ];
        let failure = boards
            .patch(&id("s1"), &id("plan"), &changes, kept)
            .unwrap_err();
        let problems = failure.problems;
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].at, "changes[2]");
        assert_eq!(problems[0].code, Code::TooLarge);
        let changes = [Change::Remove(id("v1")), scene_put("new-a")];
        let kept = vec![Ok(None), Ok(Some(held_scene("new-a")))];
        boards
            .patch(&id("s1"), &id("plan"), &changes, kept)
            .unwrap();
    }

    /// A scene item `item` of `nodes`, as JSON, held as the canvas holds it with the facts of its models.
    fn held_scene_of(
        item: &str,
        nodes: serde_json::Value,
        models: BTreeMap<String, symbios_canvas_protocol::ModelFacts>,
    ) -> HeldItem {
        let HeldItem { content, .. } = held_scene(item);
        let HeldContent::Scene {
            camera,
            orbit,
            size,
            background,
            ground,
            ambient,
            tonemapping,
            bounds,
            ..
        } = content
        else {
            unreachable!("a scene")
        };
        HeldItem {
            content: HeldContent::Scene {
                nodes: serde_json::from_value(nodes).unwrap(),
                camera,
                orbit,
                size,
                background,
                ground,
                ambient,
                tonemapping,
                models,
                bounds,
            },
            ..held(item, "a")
        }
    }

    #[test]
    fn a_boards_scenes_together_take_no_scene_past_their_shadowed_lamps_or_triangles_by_a_put_or_a_patch()
     {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        let lamps = |item: &str, count: usize| {
            held_scene_of(
                item,
                serde_json::json!(vec![
                    serde_json::json!({"light": "spot", "shadows": true});
                    count
                ]),
                BTreeMap::new(),
            )
        };
        for item in ["a", "b"] {
            boards
                .put_item(&id("s1"), &id("plan"), lamps(item, 4))
                .unwrap();
        }
        let refused = boards
            .put_item(&id("s1"), &id("plan"), lamps("c", 1))
            .unwrap_err();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (
                Code::TooLarge,
                "the board's scenes hold 9 point and spot lights that cast shadows, their models' among them, \
                 and a board's hold at most 8"
            )
        );
        // A scene in place of one of them counts in its place.
        assert!(
            boards
                .put_item(&id("s1"), &id("plan"), lamps("b", 4))
                .unwrap()
                .replaced
        );
        // A patch that takes one away first has room for a lamp more, and one that brings it beside them has not.
        let scene_put = |item: &str| {
            match put(item) {
            Change::Put(put) => Change::Put(Item {
                content: serde_json::from_value(
                    serde_json::json!({"kind": "scene", "nodes": [{"light": "spot", "shadows": true}]}),
                )
                .unwrap(),
                ..put
            }),
            _ => unreachable!("a put"),
        }
        };
        let failure = boards
            .patch(
                &id("s1"),
                &id("plan"),
                &[scene_put("c")],
                vec![Ok(Some(lamps("c", 1)))],
            )
            .unwrap_err();
        assert_eq!(
            failure
                .problems
                .iter()
                .map(|problem| (problem.at.as_str(), problem.code))
                .collect::<Vec<_>>(),
            [("changes[0]", Code::TooLarge)]
        );
        boards
            .patch(
                &id("s1"),
                &id("plan"),
                &[Change::Remove(id("a")), scene_put("c")],
                vec![Ok(None), Ok(Some(lamps("c", 1)))],
            )
            .unwrap();
        // Triangles drawn: two scenes of ten million each are the most, and a third's are past them.
        let hash = symbios_canvas_protocol::ContentHash::of(b"model").to_string();
        let facts = symbios_canvas_protocol::ModelFacts {
            format: symbios_canvas_protocol::ModelFormat::Glb,
            size: 1,
            scene: 0,
            triangles: 2_000_000,
            entities: 2,
            images: 0,
            pixels: 0,
            decoded: 1,
            animations: 0,
            animation_names: Vec::new(),
            suns: 0,
            point_lights: 0,
            spot_lights: 0,
            bounds: [[-0.5; 3], [0.5; 3]],
        };
        let models = BTreeMap::from([(hash.clone(), facts)]);
        let drawn = |item: &str, count: usize| {
            held_scene_of(
                item,
                serde_json::json!(vec![serde_json::json!({"model": hash}); count]),
                models.clone(),
            )
        };
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        for item in ["a", "b"] {
            boards
                .put_item(&id("s1"), &id("plan"), drawn(item, 5))
                .unwrap();
        }
        let refused = boards
            .put_item(&id("s1"), &id("plan"), drawn("c", 1))
            .unwrap_err();
        assert!(
            refused
                .message
                .starts_with("the board's scenes draw 22000000 triangles"),
            "{refused:?}"
        );
    }

    #[test]
    fn removing_a_board_that_is_not_there_is_no_failure() {
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();

        let removed = boards.remove(&id("s1"), &id("plan")).unwrap();
        let again = boards.remove(&id("s1"), &id("plan")).unwrap();

        assert!(removed.removed);
        assert!(!again.removed);
        assert_eq!((boards.sessions(), boards.count()), (0, 0));
    }

    #[test]
    fn a_board_kept_with_a_binding_of_the_canvass_own_keys_still_loads_as_it_is_and_takes_changes()
    {
        // A board applied before F5 and F6 became the canvas's (canvas #52) binds them; its revision reads again.
        let dir = TestDir::new("boards-canvas-keys");
        let path = dir.join("boards");
        let keys: Keys = serde_json::from_value(serde_json::json!({
            "F5": [{"send": "full"}],
            "Ctrl+F6": [{"send": "notes"}],
            "Escape": [{"send": "out"}]
        }))
        .unwrap();
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            let mut kept = document("Old", vec![held("intro", "a")], None);
            kept.keys = keys.clone();
            boards.apply(&id("s1"), &id("old"), kept, false).unwrap();
        }
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let old = boards.find(&id("s1"), &id("old")).expect("the board loads");
        assert_eq!(old.keys, keys, "as it was kept");
        assert_eq!(old.revision, 1);
        // A change to it is taken, its keys as they are.
        boards
            .put_item(&id("s1"), &id("old"), held("intro", "b"))
            .unwrap();
        let changed = boards.find(&id("s1"), &id("old")).unwrap();
        assert_eq!((changed.revision, &changed.keys), (2, &keys));
    }

    /// The revisions on disk of board `board` of session `s1` under the boards' directory `path`, in order.
    fn revisions_on_disk(path: &std::path::Path, board: &str) -> Vec<u64> {
        let mut revisions: Vec<u64> = fs::read_dir(path.join("s1").join(board))
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                name.strip_suffix(".json")?.parse().ok()
            })
            .collect();
        revisions.sort_unstable();
        revisions
    }

    #[test]
    fn a_board_refreshed_a_thousand_times_keeps_what_was_authored_and_one_refresh() {
        let dir = TestDir::new("boards-transient");
        let path = dir.join("boards");
        let (s1, chart) = (id("s1"), id("chart"));
        let refresh = |n: usize| document("Load", vec![held("load", &format!("{n} jobs"))], None);
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            boards.apply(&s1, &chart, refresh(0), false).unwrap();
            boards
                .patch(
                    &s1,
                    &chart,
                    &[Change::Title("Load, authored".into())],
                    vec![Ok(None)],
                )
                .unwrap();
            for n in 1..=1000 {
                let applied = boards
                    .apply_marked(&s1, &chart, refresh(n), false, true)
                    .unwrap();
                assert!(applied.changed);
            }
            let board = boards.find(&s1, &chart).unwrap();
            assert_eq!((board.revision, board.transient), (1002, true));
            assert_eq!(
                revisions_on_disk(&path, "chart"),
                [1, 2, 1002],
                "each refresh took the place of the one before; the authored change stays"
            );
            assert_eq!(
                boards.get(&s1, &chart, Some(2)).unwrap().title,
                "Load, authored"
            );
            let gone = boards.get(&s1, &chart, Some(500)).unwrap_err();
            assert_eq!(gone.code, Code::NoSuchRevision, "{gone:?}");
            // A refresh put as an item, and one patched, take their places too.
            boards
                .put_item_marked(&s1, &chart, held("load", "put"), true)
                .unwrap();
            boards
                .patch_marked(
                    &s1,
                    &chart,
                    &[Change::Title("Load, live".into())],
                    vec![Ok(None)],
                    true,
                )
                .unwrap();
            assert_eq!(revisions_on_disk(&path, "chart"), [1, 2, 1004]);
            // An authored call that changes nothing keeps the refresh it meets as history.
            let board = boards.find(&s1, &chart).unwrap();
            let same = document(&board.title.clone(), board.items.clone(), None);
            let applied = boards.apply(&s1, &chart, same, false).unwrap();
            assert_eq!((applied.revision, applied.changed), (1004, false));
            assert!(!boards.find(&s1, &chart).unwrap().transient);
            boards
                .apply_marked(&s1, &chart, refresh(1001), false, true)
                .unwrap();
            assert_eq!(revisions_on_disk(&path, "chart"), [1, 2, 1004, 1005]);
        }
        // A refresh read back is one still: the next revision takes its place.
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let board = boards.find(&s1, &chart).unwrap();
        assert_eq!((board.revision, board.transient), (1005, true));
        boards
            .patch(
                &s1,
                &chart,
                &[Change::Title("Load, done".into())],
                vec![Ok(None)],
            )
            .unwrap();
        assert_eq!(revisions_on_disk(&path, "chart"), [1, 2, 1004, 1006]);
        assert!(!boards.find(&s1, &chart).unwrap().transient);
    }

    /// A revision is written without waiting for the disk, so a power cut may leave the newest empty: a board made by
    /// a refresh keeps its first revision for that, and goes on from it rather than from nothing.
    #[test]
    fn a_board_made_by_a_refresh_keeps_its_first_revision_and_goes_on_from_it_after_a_crash() {
        let dir = TestDir::new("boards-transient-first");
        let path = dir.join("boards");
        let (s1, live) = (id("s1"), id("live"));
        let refresh = |n: usize| document("Load", vec![held("load", &format!("{n} jobs"))], None);
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            for n in 0..=10 {
                boards
                    .apply_marked(&s1, &live, refresh(n), false, true)
                    .unwrap();
            }
            let board = boards.find(&s1, &live).unwrap();
            assert_eq!((board.revision, board.transient), (11, true));
            assert_eq!(
                revisions_on_disk(&path, "live"),
                [1, 11],
                "the first stays, and each later refresh took the place of the one before"
            );
        }
        // The newest as a crash before its bytes reached the disk leaves it.
        fs::write(path.join("s1").join("live").join("11.json"), b"").unwrap();
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let board = boards.find(&s1, &live).expect("the board goes on");
        assert_eq!((board.revision, board.transient), (12, true));
        assert_eq!(board.items, refresh(0).items, "from its first revision");
        boards
            .apply_marked(&s1, &live, refresh(12), false, true)
            .unwrap();
        assert_eq!(
            revisions_on_disk(&path, "live"),
            [1, 13],
            "the copy of the first is a refresh, which the next one takes the place of; what does not read is set aside"
        );
        let aside = fs::read_dir(path.join("s1").join("live"))
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".unread-revision-11-")
            })
            .count();
        assert_eq!(aside, 1);
    }

    /// `board` but for when it was last in use, which a board loaded takes from the time of its latest revision's file,
    /// and one in memory from the clock as the revision was made (canvas #33).
    fn but_used(board: &Board) -> Board {
        Board {
            used: SystemTime::UNIX_EPOCH,
            ..board.clone()
        }
    }

    #[test]
    fn a_board_held_back_is_listed_and_not_made_anew_under_its_id() {
        let dir = TestDir::new("boards-held-back");
        let path = dir.join("boards");
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        }
        let plan = path.join("s1").join("plan");
        let mut newer: serde_json::Value =
            serde_json::from_slice(&fs::read(plan.join("1.json")).unwrap()).unwrap();
        newer["format"] = (FORMAT + 1).into();
        newer["revision"] = 2.into();
        fs::write(plan.join("2.json"), serde_json::to_vec(&newer).unwrap()).unwrap();

        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();

        assert_eq!(boards.count(), 0, "the board is not loaded");
        assert_eq!(
            boards.held_back(),
            [HeldBack {
                session: id("s1"),
                board: id("plan"),
                file: "2.json".into(),
                format: FORMAT + 1,
            }]
        );
        let refused = boards.make(&id("s1"), &id("plan"), "Again").unwrap_err();
        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains("held back")
                && refused.message.contains(&format!("format {}", FORMAT + 1)),
            "{refused:?}"
        );
        let applied = boards.apply(
            &id("s1"),
            &id("plan"),
            document("Again", Vec::new(), None),
            false,
        );
        assert_eq!(applied.unwrap_err().code, Code::Io);
        assert_eq!(
            revisions_on_disk(&path, "plan"),
            [1, 2],
            "its directory is left as it is"
        );
        boards
            .make(&id("s2"), &id("plan"), "Another session's")
            .unwrap();
    }

    #[test]
    fn every_revision_is_kept_on_disk_and_the_boards_come_back_at_their_latest_in_their_order() {
        let dir = TestDir::new("boards-disk");
        let path = dir.join("boards");
        let kept = {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            boards.make(&id("s2"), &id("roads"), "Roads").unwrap();
            boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
            boards
                .put_item(&id("s1"), &id("plan"), held("intro", "a"))
                .unwrap();
            boards
                .put_item(&id("s1"), &id("plan"), held("intro", "b"))
                .unwrap();
            boards
                .set_layout(
                    &id("s1"),
                    &id("plan"),
                    Some(layout(serde_json::json!({"row": [{"item": "intro"}]}))),
                )
                .unwrap();
            boards.make(&id("s1"), &id("gone"), "Gone soon").unwrap();
            boards.remove(&id("s1"), &id("gone")).unwrap();
            boards.all().to_vec()
        };

        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let first = boards.get(&id("s1"), &id("plan"), Some(2)).unwrap();
        let made = boards.make(&id("s1"), &id("notes"), "Notes").unwrap();
        let remade = boards.make(&id("s1"), &id("gone"), "Back").unwrap();

        assert_eq!(
            boards.all()[..2].iter().map(but_used).collect::<Vec<_>>(),
            kept.iter().map(but_used).collect::<Vec<_>>(),
            "every board, at its latest revision, in the order they were made"
        );
        assert_eq!(kept[1].revision, 4);
        assert!(
            kept[1].layout.is_some(),
            "the layout is kept with its revision"
        );
        assert_eq!((first.revision, first.items), (2, vec![held("intro", "a")]));
        assert!(made.created);
        assert_eq!(remade.revision, 1, "a board made again starts anew");
        let order: Vec<&str> = boards.all().iter().map(|board| board.id.as_str()).collect();
        assert_eq!(
            order,
            ["roads", "plan", "notes", "gone"],
            "new boards go after those kept"
        );
    }

    #[test]
    fn a_document_makes_the_board_replaces_what_it_holds_and_the_same_document_changes_nothing() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let row = || {
            Some(layout(
                serde_json::json!({"row": [{"item": "a"}, {"item": "b"}]}),
            ))
        };

        let made = boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![held("a", "1"), held("b", "2")], row()),
                false,
            )
            .unwrap();
        let again = boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![held("a", "1"), held("b", "2")], row()),
                false,
            )
            .unwrap();
        // The items the document does not name go; the order is the document's.
        let changed = boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![held("c", "3"), held("a", "1")], None),
                false,
            )
            .unwrap();
        let reordered = boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![held("a", "1"), held("c", "3")], None),
                false,
            )
            .unwrap();
        let retitled = boards
            .apply(
                &s1,
                &plan,
                document("Plan B", vec![held("a", "1"), held("c", "3")], None),
                false,
            )
            .unwrap();

        let answer = |revision, created, changed| BoardApplied {
            board: plan.clone(),
            revision,
            created,
            changed,
            cut: Vec::new(),
        };
        assert_eq!(made, answer(1, true, true));
        assert_eq!(again, answer(1, false, false));
        assert_eq!(changed, answer(2, false, true));
        assert_eq!(reordered, answer(3, false, true));
        assert_eq!(retitled, answer(4, false, true));
        let board = boards.get(&s1, &plan, None).unwrap();
        assert_eq!(
            (board.title.as_str(), board.items, board.layout),
            ("Plan B", vec![held("a", "1"), held("c", "3")], None)
        );
    }

    #[test]
    fn a_document_is_one_revision_on_disk_and_the_board_comes_back_as_it_says() {
        let dir = TestDir::new("boards-apply-disk");
        let path = dir.join("boards");
        let (s1, plan) = (id("s1"), id("plan"));
        let kept = {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            boards.make(&s1, &plan, "The plan").unwrap();
            boards.put_item(&s1, &plan, held("old", "x")).unwrap();
            boards
                .apply(
                    &s1,
                    &plan,
                    document("The plan", vec![held("a", "1")], None),
                    false,
                )
                .unwrap();
            boards.find(&s1, &plan).unwrap().clone()
        };

        let boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let before = boards.get(&s1, &plan, Some(2)).unwrap();

        assert_eq!(boards.find(&s1, &plan).map(but_used), Some(but_used(&kept)));
        assert_eq!(kept.revision, 3, "the whole document is one revision");
        assert_eq!(before.items, vec![held("old", "x")]);
    }

    #[test]
    fn a_change_the_disk_cannot_keep_is_undone_and_fails() {
        let dir = TestDir::new("boards-full");
        let path = dir.join("boards");
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards.make(&id("s1"), &id("plan"), "The plan").unwrap();
        // A file where the board's directory belongs: no revision can be written there.
        let board_dir = path.join("s1").join("plan");
        fs::remove_dir_all(&board_dir).unwrap();
        fs::write(&board_dir, b"in the way").unwrap();

        let put = boards
            .put_item(&id("s1"), &id("plan"), held("intro", "a"))
            .unwrap_err();
        let renamed = boards.make(&id("s1"), &id("plan"), "Renamed").unwrap_err();

        assert_eq!(put.code, Code::Io);
        assert!(
            put.message.contains("revision 2 of board `plan`"),
            "{}",
            put.message
        );
        assert_eq!(renamed.code, Code::Io);
        let board = boards.find(&id("s1"), &id("plan")).unwrap();
        assert_eq!(
            (board.revision, board.title.as_str(), board.items.len()),
            (1, "The plan", 0),
            "the board is as it was"
        );
    }

    /// An image as a board holds it, whose words a `set` can change.
    fn picture(item: &str) -> HeldItem {
        HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: HeldContent::Image {
                hash: crate::store::content_hash(item.as_bytes()),
                format: ImageFormat::Png,
                size: 1,
                width: 1,
                height: 1,
                alt: None,
            },
        }
    }

    fn set(item: &str) -> ItemSet {
        ItemSet {
            item: id(item),
            title: None,
            caption: None,
            alt: None,
            mark: None,
            marks: None,
        }
    }

    fn put(item: &str) -> Change {
        Change::Put(Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: Content::Text { text: "put".into() },
        })
    }

    /// What the socket's thread keeps for each change: a put's item, as `held` makes it.
    fn kept(changes: &[Change]) -> Vec<Result<Option<HeldItem>, Failure>> {
        changes
            .iter()
            .map(|change| {
                Ok(match change {
                    Change::Put(item) => Some(held(item.id.as_str(), "put")),
                    _ => None,
                })
            })
            .collect()
    }

    #[test]
    fn a_change_that_takes_the_boards_expressions_past_their_cap_is_refused_at_that_change() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let with = |item: &str, live: serde_json::Value| HeldItem {
            live: serde_json::from_value(live).unwrap(),
            ..held(item, item)
        };
        // 16 items, each with a `shown` of 256 nodes: the board's expressions at their cap.
        let full: Vec<HeldItem> = (0..16)
            .map(|number| {
                with(
                    &format!("t{number}"),
                    json!({"shown": {"and": vec![json!(true); 255]}}),
                )
            })
            .collect();
        boards
            .apply(&s1, &plan, document("The plan", full, None), false)
            .unwrap();
        // A title of 2 nodes, and a layout whose node's `shown` has 1.
        let titled = || with("more", json!({"title": {"format": ["{}", 1]}}));
        let shown = || layout(json!({"column": [{"item": "t0", "live": {"shown": true}}]}));
        let past = |nodes: usize, of: usize| {
            format!(
                "the board's expressions hold {nodes} nodes together, past the 4096 a board's expressions hold, and \
                 this one, of {of}, takes them past it"
            )
        };

        let changes = [
            Change::Title("Still the plan".into()),
            put("more"),
            Change::Layout(Some(shown())),
        ];
        let refused = boards
            .patch(
                &s1,
                &plan,
                &changes,
                vec![Ok(None), Ok(Some(titled())), Ok(None)],
            )
            .unwrap_err();
        let told: Vec<(&str, Option<&str>, Code, &str)> = refused
            .problems
            .iter()
            .map(|problem| {
                (
                    problem.at.as_str(),
                    problem.item.as_ref().map(Id::as_str),
                    problem.code,
                    problem.message.as_str(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [(
                "changes[1]",
                Some("more"),
                Code::TooLarge,
                format!("live.title: {}", past(4099, 2)).as_str()
            )],
            "the first expression the patch brings past the cap, counted after those it left"
        );
        let layout_only = [Change::Layout(Some(shown()))];
        let refused = boards
            .patch(&s1, &plan, &layout_only, vec![Ok(None)])
            .unwrap_err();
        assert_eq!(refused.problems[0].at, "changes[0]");
        assert_eq!(
            refused.problems[0].message,
            format!(
                "the node at layout.column[0]: live.shown: {}",
                past(4097, 1)
            )
        );
        // An `item_put` and a `layout_set` are patches of one change.
        let put_refused = boards.put_item(&s1, &plan, titled()).unwrap_err();
        assert_eq!(put_refused.code, Code::BadDocument);
        assert_eq!(
            (
                put_refused.problems[0].at.as_str(),
                put_refused.problems[0].code
            ),
            ("item.live.title", Code::TooLarge)
        );
        let set_refused = boards.set_layout(&s1, &plan, Some(shown())).unwrap_err();
        assert_eq!(set_refused.code, Code::TooLarge);
        assert_eq!(
            set_refused.message,
            format!(
                "the node at layout.column[0]: live.shown: {}",
                past(4097, 1)
            )
        );
        assert_eq!(
            boards.find(&s1, &plan).unwrap().revision,
            1,
            "nothing changed"
        );

        // Counted as the patch leaves the board: an item it removes makes room, and a patch that brings no
        // expression is never refused for them.
        let room = [Change::Remove(id("t0")), put("more")];
        boards
            .patch(&s1, &plan, &room, vec![Ok(None), Ok(Some(titled()))])
            .unwrap();
        let none = [Change::Title("The plan, v2".into())];
        boards.patch(&s1, &plan, &none, vec![Ok(None)]).unwrap();
        assert_eq!(boards.find(&s1, &plan).unwrap().revision, 3);
    }

    #[test]
    fn a_patch_makes_its_changes_in_their_order_as_one_revision_and_one_that_changes_nothing_none()
    {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![picture("a"), held("b", "2")], None),
                false,
            )
            .unwrap();
        let changes = [
            Change::Set(ItemSet {
                caption: Some(Some("0.26.3".into())),
                alt: Some(Some("a bridge".into())),
                ..set("a")
            }),
            put("c"),
            Change::Layout(Some(layout(
                json!({"row": [{"item": "a"}, {"item": "c"}, {"item": "b"}]}),
            ))),
            Change::Remove(id("b")),
            Change::Remove(id("gone")),
            Change::Title("Plan B".into()),
        ];
        let caption = [Change::Set(ItemSet {
            caption: Some(Some("0.26.3".into())),
            ..set("a")
        })];
        let taken = [Change::Set(ItemSet {
            caption: Some(None),
            ..set("a")
        })];

        let patched = boards.patch(&s1, &plan, &changes, kept(&changes)).unwrap();
        let board = boards.find(&s1, &plan).unwrap().clone();
        let again = boards.patch(&s1, &plan, &caption, kept(&caption)).unwrap();
        let nothing = boards.patch(&s1, &plan, &[], Vec::new()).unwrap();
        let away = boards.patch(&s1, &plan, &taken, kept(&taken)).unwrap();

        let answer = |revision, changed| BoardPatched {
            board: plan.clone(),
            revision,
            changed,
            cut: Vec::new(),
        };
        assert_eq!(patched, answer(2, true), "six changes are one revision");
        assert_eq!(again, answer(2, false));
        assert_eq!(nothing, answer(2, false));
        assert_eq!(away, answer(3, true));
        let mut a = picture("a");
        a.caption = Some("0.26.3".into());
        if let HeldContent::Image { alt, .. } = &mut a.content {
            *alt = Some("a bridge".into());
        }
        assert_eq!(board.title, "Plan B");
        assert_eq!(board.items, vec![a, held("c", "put")]);
        assert_eq!(
            board.layout,
            Some(layout(json!({"row": [{"item": "a"}, {"item": "c"}]}))),
            "the item removed after the layout left it"
        );
        assert_eq!(boards.find(&s1, &plan).unwrap().items[0].caption, None);
    }

    #[test]
    fn a_set_gives_and_takes_away_a_mark_and_an_images_marks_and_marks_no_other_kind() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![picture("a"), held("b", "2")], None),
                false,
            )
            .unwrap();
        let region: Vec<symbios_canvas_protocol::Mark> = serde_json::from_value(
            json!([{"at": [0, 0], "size": [1, 1], "label": "here"}, {"at": [0.5, 0.5]}]),
        )
        .unwrap();
        let given = [
            Change::Set(ItemSet {
                mark: Some(Some(true)),
                marks: Some(Some(region.clone())),
                ..set("a")
            }),
            Change::Set(ItemSet {
                mark: Some(Some(true)),
                ..set("b")
            }),
        ];
        let on_text = [Change::Set(ItemSet {
            marks: Some(Some(region.clone())),
            ..set("b")
        })];
        let taken = [
            Change::Set(ItemSet {
                mark: Some(None),
                marks: Some(None),
                ..set("a")
            }),
            Change::Set(ItemSet {
                mark: Some(Some(false)),
                // None to take away from an item that is no image is no problem.
                marks: Some(None),
                ..set("b")
            }),
        ];

        let gave = boards.patch(&s1, &plan, &given, kept(&given)).unwrap();
        let marked = boards.find(&s1, &plan).unwrap().items.clone();
        let refused = boards
            .patch(&s1, &plan, &on_text, kept(&on_text))
            .unwrap_err();
        let took = boards.patch(&s1, &plan, &taken, kept(&taken)).unwrap();
        let unmarked = boards.find(&s1, &plan).unwrap().items.clone();

        assert_eq!((gave.revision, gave.changed), (2, true));
        assert!(marked[0].mark && marked[1].mark);
        assert_eq!(marked[0].marks, region);
        let problems: Vec<(&str, Option<&str>, Code)> = refused
            .problems
            .iter()
            .map(|problem| {
                (
                    problem.at.as_str(),
                    problem.item.as_ref().map(Id::as_str),
                    problem.code,
                )
            })
            .collect();
        assert_eq!(problems, [("changes[0]", Some("b"), Code::BadContent)]);
        assert_eq!(
            refused.problems[0].message,
            "a text takes no `marks`: they are regions of an image, in its pixels"
        );
        assert_eq!((took.revision, took.changed), (3, true));
        assert_eq!(
            unmarked,
            vec![picture("a"), held("b", "2")],
            "as they were before the marks"
        );
    }

    #[test]
    fn a_change_that_takes_the_boards_marks_past_their_cap_is_refused_at_it_and_one_that_brings_none_is_not()
     {
        use symbios_canvas_protocol::{MAX_BOARD_MARKS, MAX_MARKS, Mark};
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let rings = |count: usize| {
            vec![
                Mark {
                    at: [0.0, 0.0],
                    size: None,
                    label: None,
                };
                count
            ]
        };
        let marked = |item: &str, count: usize| HeldItem {
            marks: rings(count),
            ..picture(item)
        };
        // Ten images of 100 marks: the board at its cap.
        let full: Vec<HeldItem> = (0..MAX_BOARD_MARKS / MAX_MARKS)
            .map(|number| marked(&format!("p{number}"), MAX_MARKS))
            .collect();
        boards
            .apply(&s1, &plan, document("The plan", full, None), false)
            .unwrap();
        let past = |total: usize, of: usize| {
            format!(
                "marks: the board's images hold {total} marks together, past the 1000 a board's images hold, and \
                 this item, with {of}, takes them past it"
            )
        };
        let told = |refused: &Failure| -> Vec<(String, Option<String>, Code, String)> {
            refused
                .problems
                .iter()
                .map(|problem| {
                    (
                        problem.at.clone(),
                        problem.item.as_ref().map(|item| item.as_str().to_owned()),
                        problem.code,
                        problem.message.clone(),
                    )
                })
                .collect()
        };

        // A put that brings a mark, told at its change, and a `set` that gives one, counted after the marks the
        // patch leaves as they were.
        let put_one = [Change::Title("Still the plan".into()), put("q")];
        let refused = boards
            .patch(
                &s1,
                &plan,
                &put_one,
                vec![Ok(None), Ok(Some(marked("q", 1)))],
            )
            .unwrap_err();
        assert_eq!(
            told(&refused),
            [(
                "changes[1]".to_owned(),
                Some("q".to_owned()),
                Code::TooLarge,
                past(1001, 1)
            )]
        );
        let set_two = [
            put("q"),
            Change::Set(ItemSet {
                marks: Some(Some(rings(2))),
                ..set("q")
            }),
        ];
        let refused = boards
            .patch(&s1, &plan, &set_two, vec![Ok(Some(picture("q"))), Ok(None)])
            .unwrap_err();
        assert_eq!(
            told(&refused),
            [(
                "changes[1]".to_owned(),
                Some("q".to_owned()),
                Code::TooLarge,
                past(1002, 2)
            )]
        );
        // An `item_put` is a patch of one change.
        let put_refused = boards.put_item(&s1, &plan, marked("q", 1)).unwrap_err();
        assert_eq!(put_refused.code, Code::BadDocument);
        assert_eq!(
            (
                put_refused.problems[0].at.as_str(),
                put_refused.problems[0].item.as_ref().map(Id::as_str),
                put_refused.problems[0].code
            ),
            ("item.marks", Some("q"), Code::TooLarge)
        );
        assert_eq!(
            boards.find(&s1, &plan).unwrap().revision,
            1,
            "nothing changed"
        );

        // Counted as the change leaves the board: an item's marks replaced at the cap are no more, and an item
        // removed makes room.
        let again = HeldItem {
            title: Some("p0 again".into()),
            ..marked("p0", MAX_MARKS)
        };
        boards.put_item(&s1, &plan, again).unwrap();
        let room = [Change::Remove(id("p0")), put("q")];
        boards
            .patch(&s1, &plan, &room, vec![Ok(None), Ok(Some(marked("q", 1)))])
            .unwrap();
        assert_eq!(boards.find(&s1, &plan).unwrap().revision, 3);

        // A board past the cap already, which no change could make: a change that brings no marks is never refused,
        // so that marks can always be taken away; one that brings any is.
        let over: Vec<HeldItem> = (0..12)
            .map(|number| marked(&format!("p{number}"), MAX_MARKS))
            .collect();
        boards
            .apply(&s1, &plan, document("Over", over, None), false)
            .unwrap();
        let none = [
            Change::Title("Over, still".into()),
            put("t"),
            Change::Set(ItemSet {
                marks: Some(None),
                ..set("p0")
            }),
            Change::Set(ItemSet {
                caption: Some(Some("fewer".into())),
                ..set("p1")
            }),
        ];
        boards
            .patch(&s1, &plan, &none, kept(&none))
            .expect("a patch that brings no marks, the board past the cap after it");
        let fewer = [Change::Set(ItemSet {
            marks: Some(Some(rings(1))),
            ..set("p1")
        })];
        let refused = boards.patch(&s1, &plan, &fewer, kept(&fewer)).unwrap_err();
        assert_eq!(
            told(&refused),
            [(
                "changes[0]".to_owned(),
                Some("p1".to_owned()),
                Code::TooLarge,
                past(1001, 1)
            )],
            "past the cap still, by the marks the other images keep"
        );
        boards
            .put_item(&s1, &plan, marked("p2", 0))
            .expect("a put that takes an image's marks away");
    }

    #[test]
    fn a_patch_with_problems_changes_nothing_and_tells_each_once_at_its_change() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        boards
            .apply(
                &s1,
                &plan,
                document("The plan", vec![picture("a"), held("b", "2")], None),
                false,
            )
            .unwrap();
        let changes = [
            Change::Set(ItemSet {
                caption: Some(Some("x".into())),
                ..set("gone")
            }),
            Change::Set(ItemSet {
                alt: Some(Some("words".into())),
                ..set("b")
            }),
            Change::Set(set("a")),
            put("broken"),
            // Checked as if the put before had worked: no problem of its own.
            Change::Set(ItemSet {
                caption: Some(Some("fine".into())),
                ..set("broken")
            }),
            Change::Layout(Some(layout(
                json!({"row": [{"item": "broken"}, {"item": "missing"}]}),
            ))),
            Change::Title("x".repeat(MAX_LABEL_BYTES + 1)),
            Change::Remove(id("a")),
            Change::Set(ItemSet {
                title: Some(Some("t".into())),
                ..set("a")
            }),
        ];
        let mut kept = kept(&changes);
        kept[3] = Err(Failure::new(
            Code::NoSuchContent,
            "the canvas's store has no content",
            "put it first",
        ));
        let before = boards.find(&s1, &plan).unwrap().clone();

        let failure = boards.patch(&s1, &plan, &changes, kept).unwrap_err();
        let elsewhere = boards.patch(&s1, &id("nope"), &[], Vec::new()).unwrap_err();

        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure.message.starts_with("the patch has 7 problems"),
            "{}",
            failure.message
        );
        let found: Vec<(&str, Option<&str>, Code)> = failure
            .problems
            .iter()
            .map(|problem| {
                (
                    problem.at.as_str(),
                    problem.item.as_ref().map(Id::as_str),
                    problem.code,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("changes[0]", Some("gone"), Code::NoSuchItem),
                ("changes[1]", Some("b"), Code::BadDocument),
                ("changes[2]", Some("a"), Code::BadDocument),
                ("changes[3]", Some("broken"), Code::NoSuchContent),
                ("changes[5]", None, Code::BadLayout),
                ("changes[6]", None, Code::TooLarge),
                ("changes[8]", Some("a"), Code::NoSuchItem),
            ]
        );
        assert!(
            failure.problems[4].message.contains("`missing`"),
            "{}",
            failure.problems[4].message
        );
        assert_eq!(boards.find(&s1, &plan), Some(&before), "nothing changed");
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
    }

    #[test]
    fn a_full_board_takes_a_new_item_in_a_patch_once_a_remove_before_it_makes_room() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let full = (0..MAX_BOARD_ITEMS)
            .map(|n| held(&format!("i{n}"), "x"))
            .collect();
        boards
            .apply(&s1, &plan, document("Full", full, None), false)
            .unwrap();
        let crowded = [put("new")];
        let room = [
            Change::Remove(id("i0")),
            put("new"),
            Change::Set(ItemSet {
                caption: Some(Some("in".into())),
                ..set("new")
            }),
        ];

        let refused = boards
            .patch(&s1, &plan, &crowded, kept(&crowded))
            .unwrap_err();
        let patched = boards.patch(&s1, &plan, &room, kept(&room)).unwrap();

        let found: Vec<(&str, Code)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(found, [("changes[0]", Code::TooLarge)]);
        assert_eq!((patched.revision, patched.changed), (2, true));
        let board = boards.find(&s1, &plan).unwrap();
        assert_eq!(board.items.len(), MAX_BOARD_ITEMS);
        assert_eq!(
            board.items[MAX_BOARD_ITEMS - 1].caption.as_deref(),
            Some("in")
        );
    }

    #[test]
    fn a_put_with_a_problem_of_its_own_on_a_full_board_is_told_that_the_board_is_full_as_well() {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let full = (0..MAX_BOARD_ITEMS)
            .map(|n| held(&format!("i{n}"), "x"))
            .collect();
        boards
            .apply(&s1, &plan, document("Full", full, None), false)
            .unwrap();
        let changes = [put("new"), put("i0")];
        let missing = || {
            Err(Failure::new(
                Code::NoSuchContent,
                "the canvas's store has no content",
                "put it first",
            ))
        };

        let refused = boards
            .patch(&s1, &plan, &changes, vec![missing(), missing()])
            .unwrap_err();

        let found: Vec<(&str, Code)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            found,
            [
                ("changes[0]", Code::NoSuchContent),
                ("changes[0]", Code::TooLarge),
                // An item the board has takes its own place.
                ("changes[1]", Code::NoSuchContent),
            ]
        );
    }

    #[test]
    fn the_items_a_patch_removes_leave_its_layout_together_and_one_put_again_is_in_it_once_a_layout_names_it()
     {
        let mut boards = Boards::default();
        let (s1, plan) = (id("s1"), id("plan"));
        boards
            .apply(
                &s1,
                &plan,
                document(
                    "The plan",
                    vec![
                        held("a", "1"),
                        held("b", "2"),
                        held("c", "3"),
                        held("d", "4"),
                    ],
                    Some(layout(json!({"column": [
                        {"row": [{"item": "a"}, {"item": "b"}]},
                        {"column": [{"item": "c"}, {"item": "d"}]}
                    ]}))),
                ),
                false,
            )
            .unwrap();
        let removes = [
            Change::Remove(id("c")),
            Change::Remove(id("d")),
            Change::Remove(id("a")),
            put("a"),
        ];
        let named_again = [
            Change::Remove(id("b")),
            put("b"),
            Change::Layout(Some(layout(json!({"row": [{"item": "a"}, {"item": "b"}]})))),
        ];
        let after_a_layout = [
            Change::Layout(Some(layout(json!({"row": [{"item": "b"}, {"item": "a"}]})))),
            Change::Remove(id("a")),
        ];
        let mut patched = |changes: &[Change]| {
            boards.patch(&s1, &plan, changes, kept(changes)).unwrap();
            let board = boards.find(&s1, &plan).unwrap();
            let items: Vec<String> = board.items.iter().map(|item| item.id.to_string()).collect();
            (board.layout.clone(), items, board.revision)
        };

        assert_eq!(
            patched(&removes),
            (
                Some(layout(json!({"column": [{"row": [{"item": "b"}]}]}))),
                vec!["b".to_owned(), "a".to_owned()],
                2
            ),
            "the column they emptied goes, and `a`, put again, follows below the layout"
        );
        assert_eq!(
            patched(&named_again),
            (
                Some(layout(json!({"row": [{"item": "a"}, {"item": "b"}]}))),
                vec!["a".to_owned(), "b".to_owned()],
                3
            )
        );
        assert_eq!(
            patched(&after_a_layout),
            (
                Some(layout(json!({"row": [{"item": "b"}]}))),
                vec!["b".to_owned()],
                4
            )
        );
    }

    /// A document of no items that declares `state`, each name with its starting value.
    fn stated(title: &str, state: State) -> Document {
        Document {
            state,
            ..document(title, Vec::new(), None)
        }
    }

    /// The state of `pairs`, each a name with its value.
    fn state_of<const N: usize>(pairs: [(&str, StateValue); N]) -> State {
        pairs
            .into_iter()
            .map(|(name, value)| (id(name), value))
            .collect()
    }

    fn number(value: f64) -> StateValue {
        StateValue::Number(value)
    }

    fn text(value: &str) -> StateValue {
        StateValue::Text(value.to_owned())
    }

    /// Where each problem of `failure` is, with its code.
    fn places(failure: &Failure) -> Vec<(&str, Code)> {
        failure
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect()
    }

    #[test]
    fn an_apply_keeps_each_value_its_document_still_declares_of_its_type_and_starts_the_rest() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let first = || {
            stated(
                "Song",
                state_of([
                    ("bpm", number(90.0)),
                    ("key", text("Am")),
                    ("looped", StateValue::Bool(true)),
                ]),
            )
        };
        // `bpm` gets a new starting value of its type, `looped` one of another type; `key` goes, `swing` comes.
        let second = || {
            stated(
                "Song",
                state_of([
                    ("bpm", number(100.0)),
                    ("looped", text("twice")),
                    ("swing", number(0.5)),
                ]),
            )
        };
        let values = |boards: &Boards| boards.find(&s1, &song).unwrap().values.clone();

        let made = boards.apply(&s1, &song, first(), false).unwrap();
        let started = values(&boards);
        boards
            .set_state(
                &s1,
                &song,
                &state_of([("bpm", number(120.0)), ("key", text("C"))]),
            )
            .unwrap();
        let again = boards.apply(&s1, &song, first(), false).unwrap();
        let left_alone = values(&boards);
        let changed = boards.apply(&s1, &song, second(), false).unwrap();
        let followed = values(&boards);
        boards
            .set_state(&s1, &song, &state_of([("bpm", number(140.0))]))
            .unwrap();
        let reset = boards.apply(&s1, &song, second(), true).unwrap();
        let started_again = values(&boards);

        assert_eq!((made.revision, made.created), (1, true));
        assert_eq!(
            started,
            first().state,
            "a new board starts from its starting values"
        );
        assert_eq!((again.revision, again.changed), (1, false));
        assert_eq!(
            left_alone,
            state_of([
                ("bpm", number(120.0)),
                ("key", text("C")),
                ("looped", StateValue::Bool(true)),
            ]),
            "the same document leaves the values alone"
        );
        assert_eq!((changed.revision, changed.changed), (2, true));
        assert_eq!(
            followed,
            state_of([
                ("bpm", number(120.0)),
                ("looped", text("twice")),
                ("swing", number(0.5)),
            ])
        );
        assert_eq!(
            (reset.revision, reset.changed),
            (2, false),
            "starting again is no revision"
        );
        assert_eq!(started_again, second().state);
        assert_eq!(
            boards.get(&s1, &song, None).unwrap().state,
            second().state,
            "the board's answer gives its starting values"
        );
    }

    #[test]
    fn a_patch_declares_names_and_takes_them_away_by_the_same_rule_and_other_changes_leave_the_values()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        boards
            .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
            .unwrap();
        let declare = |names: Vec<(&str, Option<StateValue>)>| {
            Change::State(
                names
                    .into_iter()
                    .map(|(name, start)| (id(name), start))
                    .collect(),
            )
        };
        let mut patched = |change: Change| {
            let changes = [change];
            let patched = boards.patch(&s1, &song, &changes, kept(&changes)).unwrap();
            let board = boards.find(&s1, &song).unwrap();
            (patched.revision, patched.changed, board.values.clone())
        };

        let added = patched(declare(vec![
            ("bpm", Some(number(100.0))),
            ("key", Some(text("Am"))),
        ]));
        let gone = patched(declare(vec![("bpm", None)]));
        let back = patched(declare(vec![("bpm", Some(number(90.0)))]));
        let nothing = patched(declare(vec![("swing", None)]));
        boards
            .set_state(&s1, &song, &state_of([("bpm", number(150.0))]))
            .unwrap();
        boards.make(&s1, &song, "Song, v2").unwrap();
        boards.put_item(&s1, &song, held("a", "1")).unwrap();
        boards
            .set_layout(&s1, &song, Some(layout(json!({"row": [{"item": "a"}]}))))
            .unwrap();
        boards.remove_item(&s1, &song, &id("a")).unwrap();

        assert_eq!(
            added,
            (
                2,
                true,
                state_of([("bpm", number(120.0)), ("key", text("Am"))])
            )
        );
        assert_eq!(gone, (3, true, state_of([("key", text("Am"))])));
        assert_eq!(
            back,
            (
                4,
                true,
                state_of([("bpm", number(90.0)), ("key", text("Am"))])
            ),
            "a name declared again starts again"
        );
        assert_eq!(
            (nothing.0, nothing.1),
            (4, false),
            "a name the board does not declare, declared no more, changes nothing"
        );
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(
            (board.revision, &board.values),
            (8, &state_of([("bpm", number(150.0)), ("key", text("Am"))])),
            "a title, an item and a layout leave the values as they are"
        );
    }

    #[test]
    fn a_patch_that_would_declare_more_names_than_a_board_holds_is_refused_at_its_change() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let full: State = (0..MAX_STATE_NAMES)
            .map(|n| (id(&format!("n{n}")), number(0.0)))
            .collect();
        boards
            .apply(&s1, &song, stated("Song", full), false)
            .unwrap();
        let one_more = [Change::State(
            [(id("more"), Some(number(1.0)))].into_iter().collect(),
        )];
        let in_place = [Change::State(
            [(id("n0"), None), (id("more"), Some(number(1.0)))]
                .into_iter()
                .collect(),
        )];

        let refused = boards
            .patch(&s1, &song, &one_more, kept(&one_more))
            .unwrap_err();
        let swapped = boards
            .patch(&s1, &song, &in_place, kept(&in_place))
            .unwrap();

        assert_eq!(places(&refused), [("changes[0]", Code::TooLarge)]);
        assert!(
            refused.problems[0]
                .message
                .contains("would declare 1001 names"),
            "{}",
            refused.problems[0].message
        );
        assert_eq!((swapped.revision, swapped.changed), (2, true));
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(board.state.len(), MAX_STATE_NAMES);
        assert_eq!(board.values.get(&id("more")), Some(&number(1.0)));
    }

    #[test]
    fn values_are_set_together_or_not_at_all_each_of_its_names_type_and_make_no_revision() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                stated(
                    "Song",
                    state_of([("bpm", number(90.0)), ("key", text("Am"))]),
                ),
                false,
            )
            .unwrap();

        let set = boards
            .set_state(
                &s1,
                &song,
                &state_of([("bpm", number(120.0)), ("key", text("C"))]),
            )
            .unwrap();
        let same = boards
            .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
            .unwrap();
        let refused = boards
            .set_state(
                &s1,
                &song,
                &state_of([
                    ("bpm", text("fast")),
                    ("key", text("D")),
                    ("tempo", number(1.0)),
                ]),
            )
            .unwrap_err();
        let too_long = boards
            .set_state(
                &s1,
                &song,
                &state_of([("key", text(&"x".repeat(MAX_STATE_TEXT_BYTES + 1)))]),
            )
            .unwrap_err();
        let elsewhere = boards
            .set_state(&id("s2"), &song, &state_of([("bpm", number(1.0))]))
            .unwrap_err();

        let written = |changed| StateWritten {
            board: song.clone(),
            changed,
        };
        assert_eq!(set, written(true));
        assert_eq!(
            same,
            written(false),
            "values set to what they are change nothing"
        );
        assert_eq!(refused.code, Code::BadDocument);
        assert_eq!(
            places(&refused),
            [
                ("values.bpm", Code::BadDocument),
                ("values.tempo", Code::NoSuchState)
            ]
        );
        assert_eq!(
            refused.problems[0].message,
            "`bpm` is a number, and this value is text"
        );
        assert!(
            refused.problems[1].hint.contains("canvas board apply"),
            "{}",
            refused.problems[1].hint
        );
        assert_eq!(places(&too_long), [("values.key", Code::TooLarge)]);
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(
            (board.revision, &board.values),
            (1, &state_of([("bpm", number(120.0)), ("key", text("C"))])),
            "values with problems change nothing, and values make no revision"
        );
    }

    #[test]
    fn state_get_gives_every_value_or_those_asked_for_and_names_each_name_the_board_does_not_declare()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let declared = state_of([
            ("bpm", number(90.0)),
            ("key", text("Am")),
            ("looped", StateValue::Bool(false)),
        ]);
        boards
            .apply(&s1, &song, stated("Song", declared.clone()), false)
            .unwrap();
        boards.make(&s1, &id("plain"), "Plain").unwrap();

        let every = boards.state(&s1, &song, &[]).unwrap();
        let asked = boards
            .state(&s1, &song, &[id("key"), id("bpm"), id("key")])
            .unwrap();
        let one = boards
            .state(&s1, &song, &[id("bpm"), id("tempo")])
            .unwrap_err();
        let many = boards
            .state(
                &s1,
                &song,
                &[id("tempo"), id("bpm"), id("mode"), id("tempo")],
            )
            .unwrap_err();
        let none = boards.state(&s1, &id("plain"), &[]).unwrap();
        let elsewhere = boards.state(&id("s2"), &song, &[]).unwrap_err();

        assert_eq!(
            every,
            StateRead {
                board: song.clone(),
                state: declared,
                clocks: Default::default(),
            }
        );
        assert_eq!(
            asked.state,
            state_of([("bpm", number(90.0)), ("key", text("Am"))])
        );
        assert_eq!(one.code, Code::NoSuchState);
        assert_eq!(one.message, "board `song` declares no `tempo` in its state");
        assert_eq!(
            many.message,
            "board `song` declares none of `tempo`, `mode` in its state"
        );
        assert!(many.hint.contains("canvas state get song"), "{}", many.hint);
        assert!(
            none.state.is_empty(),
            "a board that declares no state has no values"
        );
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
    }

    #[test]
    fn the_values_are_kept_beside_the_revisions_and_come_back_for_the_names_the_latest_revision_declares()
     {
        let dir = TestDir::new("boards-values");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let open = || Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let file = path.join("s1").join("song").join("state.json");
        let declared = state_of([("bpm", number(90.0)), ("key", text("Am"))]);
        let at_first = {
            let mut boards = open();
            boards
                .apply(&s1, &song, stated("Song", declared.clone()), false)
                .unwrap();
            let at_first = file.exists();
            boards
                .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
                .unwrap();
            assert!(file.exists());
            // Values set to what they are, and the same document again, write nothing.
            fs::remove_file(&file).unwrap();
            boards
                .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
                .unwrap();
            boards
                .apply(&s1, &song, stated("Song", declared.clone()), false)
                .unwrap();
            assert!(!file.exists());
            boards
                .set_state(&s1, &song, &state_of([("key", text("C"))]))
                .unwrap();
            at_first
        };

        let back = open().find(&s1, &song).unwrap().values.clone();
        // Values that a later revision does not declare, or not with their type, give way to its starting values.
        let written = json!({"session": "s1", "board": "song", "values": {"bpm": "fast", "key": "D", "gone": 1}});
        fs::write(&file, written.to_string()).unwrap();
        let followed = open().find(&s1, &song).unwrap().values.clone();
        fs::write(&file, b"{\"values\": ").unwrap();
        let mut boards = open();
        let unread = boards.find(&s1, &song).unwrap().values.clone();
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(60.0))])),
                false,
            )
            .unwrap();
        let first = boards.get(&s1, &song, Some(1)).unwrap();
        boards
            .set_state(&s1, &song, &state_of([("bpm", number(70.0))]))
            .unwrap();
        boards.remove(&s1, &song).unwrap();
        boards
            .apply(&s1, &song, stated("Song", declared.clone()), false)
            .unwrap();
        // One canvas at a time keeps a data directory.
        drop(boards);
        let remade = open().find(&s1, &song).unwrap().values.clone();

        assert!(
            !at_first,
            "a board at its starting values needs no file for them"
        );
        assert_eq!(back, state_of([("bpm", number(120.0)), ("key", text("C"))]));
        assert_eq!(
            followed,
            state_of([("bpm", number(90.0)), ("key", text("D"))])
        );
        assert_eq!(
            unread, declared,
            "values that do not read give way to the starting values"
        );
        assert_eq!(
            first.state, declared,
            "a revision keeps its starting values"
        );
        assert_eq!(
            remade, declared,
            "a board made again starts anew, its old values gone with it"
        );
    }

    #[test]
    fn values_the_disk_cannot_keep_change_nothing_or_wait_behind_a_kept_revision_for_a_later_frame()
    {
        let dir = TestDir::new("boards-values-full");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let declared = state_of([("bpm", number(90.0)), ("key", text("Am"))]);
        boards
            .apply(&s1, &song, stated("Song", declared.clone()), false)
            .unwrap();
        // A directory where the values' file belongs: revisions can still be written, and values cannot.
        let file = path.join("s1").join("song").join("state.json");
        fs::create_dir(&file).unwrap();

        let refused = boards
            .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
            .unwrap_err();
        let unchanged = boards.find(&s1, &song).unwrap().values.clone();
        let applied = boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        let waiting = boards.has_unsaved();
        fs::remove_dir(&file).unwrap();
        let now = Instant::now();
        boards.save_values(now);
        let too_soon = file.exists();
        boards.save_values(now + RETRY_AFTER);

        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains("values of board `song`"),
            "{}",
            refused.message
        );
        assert_eq!(unchanged, declared);
        assert_eq!((applied.revision, applied.changed), (2, true));
        assert!(waiting, "the revision is kept, and its values wait");
        assert!(!too_soon, "a disk that failed is not tried again at once");
        assert!(file.is_file() && !boards.has_unsaved());
        // One canvas at a time keeps a data directory.
        drop(boards);
        let back = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(
            back.find(&s1, &song).unwrap().values,
            state_of([("bpm", number(90.0))])
        );
    }

    #[test]
    fn a_name_a_patch_declares_no_more_or_gives_another_type_starts_again_though_a_later_change_declares_it_as_it_was()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let declared = state_of([("bpm", number(90.0)), ("key", text("Am"))]);
        boards
            .apply(&s1, &song, stated("Song", declared), false)
            .unwrap();
        let set = |boards: &mut Boards| {
            boards
                .set_state(
                    &s1,
                    &song,
                    &state_of([("bpm", number(120.0)), ("key", text("C"))]),
                )
                .unwrap();
        };
        let declare = |name: &str, start: Option<StateValue>| {
            Change::State([(id(name), start)].into_iter().collect())
        };
        let patched = |boards: &mut Boards, changes: &[Change]| {
            let patched = boards.patch(&s1, &song, changes, kept(changes)).unwrap();
            let board = boards.find(&s1, &song).unwrap();
            (patched.revision, patched.changed, board.values.clone())
        };

        set(&mut boards);
        let dropped = patched(
            &mut boards,
            &[declare("bpm", None), declare("bpm", Some(number(90.0)))],
        );
        set(&mut boards);
        let retyped = patched(
            &mut boards,
            &[
                declare("bpm", Some(text("fast"))),
                declare("bpm", Some(number(90.0))),
            ],
        );
        set(&mut boards);
        let moved = patched(
            &mut boards,
            &[declare("bpm", None), declare("bpm", Some(number(100.0)))],
        );

        let started = |bpm| state_of([("bpm", number(bpm)), ("key", text("C"))]);
        assert_eq!(
            dropped,
            (1, false, started(90.0)),
            "the document comes out as it was: the value starts again, and no revision is made"
        );
        assert_eq!(retyped, (1, false, started(90.0)));
        assert_eq!(
            moved,
            (2, true, started(100.0)),
            "a new starting value of the same type, after the name went, starts it again"
        );
    }

    /// The state of `count` names `t00`, `t01` and on, each holding a text of `len` bytes.
    fn texts(count: usize, len: usize) -> State {
        (0..count)
            .map(|n| (id(&format!("t{n:02}")), text(&"w".repeat(len))))
            .collect()
    }

    #[test]
    fn a_boards_starting_values_and_its_values_hold_at_most_a_mebibyte_of_text_each() {
        use symbios_canvas_protocol::MAX_STATE_BYTES;

        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let full = MAX_STATE_BYTES / MAX_STATE_TEXT_BYTES;
        // One byte short of the cap in starting values, every name a text but `bpm`.
        let mut declared = texts(full - 1, MAX_STATE_TEXT_BYTES);
        declared.insert(id("last"), text(&"w".repeat(MAX_STATE_TEXT_BYTES - 1)));
        declared.insert(id("bpm"), number(90.0));
        boards
            .apply(&s1, &song, stated("Song", declared.clone()), false)
            .unwrap();
        let declare = |name: &str, start: &str| {
            Change::State([(id(name), Some(text(start)))].into_iter().collect())
        };
        let at_the_cap = [declare("one", "w")];
        let past = [
            Change::Title("Song, v2".into()),
            declare("two", "w"),
            Change::State([(id("two"), None)].into_iter().collect()),
        ];
        let in_place = [
            Change::State([(id("last"), None)].into_iter().collect()),
            declare("two", &"w".repeat(MAX_STATE_TEXT_BYTES - 1)),
        ];

        let patched = boards
            .patch(&s1, &song, &at_the_cap, kept(&at_the_cap))
            .unwrap();
        let refused = boards.patch(&s1, &song, &past, kept(&past)).unwrap_err();
        let swapped = boards
            .patch(&s1, &song, &in_place, kept(&in_place))
            .unwrap();

        assert_eq!((patched.revision, patched.changed), (2, true));
        assert_eq!(places(&refused), [("changes[1]", Code::TooLarge)]);
        assert_eq!(
            refused.problems[0].message,
            format!(
                "the starting values of board `song` would hold {} bytes of text together, past the cap of \
                 {MAX_STATE_BYTES} for a board's state",
                MAX_STATE_BYTES + 1
            )
        );
        assert_eq!(swapped.revision, 3, "a name taken away first makes room");

        // The values: the starting values of a board of short texts, set to the cap and one byte past it.
        let short = texts(full, 0)
            .into_iter()
            .chain([(id("more"), text(""))])
            .collect();
        boards
            .apply(&s1, &id("mix"), stated("Mix", short), false)
            .unwrap();
        let set_full = boards
            .set_state(&s1, &id("mix"), &texts(full, MAX_STATE_TEXT_BYTES))
            .unwrap();
        let set_past = boards
            .set_state(&s1, &id("mix"), &state_of([("more", text("w"))]))
            .unwrap_err();
        // A document that declares one more text keeps the values there, which would pass the cap with its own.
        let mut more = texts(full, 0);
        more.insert(id("more"), text(""));
        more.insert(id("new"), text("w"));
        let kept_past = boards
            .apply(&s1, &id("mix"), stated("Mix", more.clone()), false)
            .unwrap_err();
        let started = boards
            .apply(&s1, &id("mix"), stated("Mix", more), true)
            .unwrap();

        assert!(set_full.changed);
        assert_eq!(set_past.code, Code::BadDocument);
        assert_eq!(places(&set_past), [("values", Code::TooLarge)]);
        assert!(
            set_past.problems[0]
                .message
                .starts_with("the values of board `mix` would hold"),
            "{}",
            set_past.problems[0].message
        );
        assert_eq!(kept_past.code, Code::TooLarge);
        assert!(
            kept_past.hint.contains("--reset-state"),
            "{}",
            kept_past.hint
        );
        assert_eq!((started.revision, started.changed), (2, true));
        let mix = boards.find(&s1, &id("mix")).unwrap();
        assert_eq!(mix.values.get(&id("new")), Some(&text("w")));
        assert_eq!(mix.values.get(&id("t00")), Some(&text("")));
    }

    #[test]
    fn values_the_disk_cannot_write_beside_their_place_change_nothing_and_fail_the_change() {
        let dir = TestDir::new("boards-values-unwritten");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let declared = state_of([("bpm", number(90.0))]);
        boards
            .apply(&s1, &song, stated("Song", declared.clone()), false)
            .unwrap();
        // A file where the board's directory belongs: nothing can be written there.
        let board_dir = path.join("s1").join("song");
        fs::remove_dir_all(&board_dir).unwrap();
        fs::write(&board_dir, b"in the way").unwrap();

        let refused = boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", text("fast"))])),
                false,
            )
            .unwrap_err();

        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains("the values of board `song`"),
            "the values are written first: {}",
            refused.message
        );
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(
            (board.revision, &board.state, &board.values, board.unsaved),
            (1, &declared, &declared, false),
            "the board is as it was"
        );
    }

    /// The names of the files in `dir`.
    fn files_in(dir: &std::path::Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_revision_the_disk_cannot_keep_leaves_the_values_on_disk_as_they_were() {
        let dir = TestDir::new("boards-values-revision");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        boards
            .set_state(&s1, &song, &state_of([("bpm", number(120.0))]))
            .unwrap();
        let board_dir = path.join("s1").join("song");
        let file = board_dir.join("state.json");
        let before = fs::read(&file).unwrap();
        // A directory where revision 2 belongs: the values can be written beside their place, and the revision not.
        fs::create_dir(board_dir.join("2.json")).unwrap();

        let refused = boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", text("fast"))])),
                false,
            )
            .unwrap_err();

        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains("revision 2 of board `song`"),
            "{}",
            refused.message
        );
        assert_eq!(
            fs::read(&file).unwrap(),
            before,
            "the values file is untouched"
        );
        assert_eq!(
            files_in(&board_dir),
            BTreeSet::from([
                "1.json".to_owned(),
                "2.json".to_owned(),
                "state.json".to_owned()
            ]),
            "the values written beside their place are gone"
        );
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(
            (board.revision, &board.values),
            (1, &state_of([("bpm", number(120.0))]))
        );
    }

    #[test]
    fn values_that_wait_wake_the_canvas_to_be_tried_again_and_are_written_when_it_ends() {
        use std::sync::mpsc;

        use bevy::prelude::{App, Last};

        let dir = TestDir::new("boards-values-exit");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        // A directory where the values' file belongs: the values are written beside it, and not moved there.
        let file = path.join("s1").join("song").join("state.json");
        fs::create_dir(&file).unwrap();
        let changed = state_of([("bpm", number(90.0)), ("key", text("Am"))]);
        let applied = boards
            .apply(&s1, &song, stated("Song", changed.clone()), false)
            .unwrap();
        assert_eq!((applied.revision, applied.changed), (2, true));
        assert!(
            boards.has_unsaved(),
            "the revision is kept, and its values wait"
        );
        let (wake, wakes) = mpsc::channel();
        let mut app = App::new();
        app.insert_resource(boards)
            .insert_resource(Waker::Headless(wake))
            .add_systems(Last, keep_values);

        let started = Instant::now();
        app.update();
        let woken = wakes.recv_timeout(Duration::from_secs(10));
        let waited = started.elapsed();
        // Tried again, it fails again, and waits once more; the canvas ends before that.
        app.update();
        fs::remove_dir(&file).unwrap();
        app.world_mut().write_message(AppExit::Success);
        app.update();

        assert!(woken.is_ok(), "an idle canvas is woken for the try");
        assert!(waited >= RETRY_AFTER / 2, "not at once: {waited:?}");
        let boards = app.world().resource::<Boards>();
        assert!(file.is_file() && !boards.has_unsaved());
        drop(app);
        let back = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(back.find(&s1, &song).unwrap().values, changed);
    }

    /// An item that is the control `wire` describes, as the board holds it.
    fn control(item: &str, wire: serde_json::Value) -> HeldItem {
        HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: serde_json::from_value(wire).unwrap(),
        }
    }

    /// A patch's put of the control `wire` describes, with what the socket's thread keeps for it.
    fn put_control(
        item: &str,
        wire: serde_json::Value,
    ) -> (Change, Result<Option<HeldItem>, Failure>) {
        let put = Change::Put(Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: serde_json::from_value(wire.clone()).unwrap(),
        });
        (put, Ok(Some(control(item, wire))))
    }

    /// A patch's `state` change of `names`, each with its starting value or with none.
    fn declare<const N: usize>(
        names: [(&str, Option<StateValue>); N],
    ) -> (Change, Result<Option<HeldItem>, Failure>) {
        let names = names
            .into_iter()
            .map(|(name, start)| (id(name), start))
            .collect();
        (Change::State(names), Ok(None))
    }

    #[test]
    fn a_control_put_on_a_board_shows_a_value_its_state_declares_of_its_type() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                stated(
                    "Song",
                    state_of([("bpm", number(90.0)), ("key", text("Am"))]),
                ),
                false,
            )
            .unwrap();

        let undeclared = boards
            .put_item(
                &s1,
                &song,
                control(
                    "go",
                    json!({"kind": "button", "label": "Go", "value": "presses"}),
                ),
            )
            .unwrap_err();
        let retyped = boards
            .put_item(
                &s1,
                &song,
                control("loop", json!({"kind": "toggle", "value": "key"})),
            )
            .unwrap_err();
        let numbers = boards
            .put_item(
                &s1,
                &song,
                control(
                    "pick",
                    json!({"kind": "choice", "value": "key", "options": [1, 2]}),
                ),
            )
            .unwrap_err();
        let picked = boards
            .put_item(
                &s1,
                &song,
                control(
                    "pick",
                    json!({"kind": "choice", "value": "key", "options": ["Am", "C"]}),
                ),
            )
            .unwrap();

        assert_eq!(undeclared.code, Code::BadDocument);
        assert_eq!(
            places(&undeclared),
            [("item.content.value", Code::NoSuchState)]
        );
        assert_eq!(undeclared.problems[0].item, Some(id("go")));
        assert_eq!(
            places(&retyped),
            [("item.content.value", Code::BadDocument)]
        );
        assert_eq!(
            retyped.problems[0].message,
            "the toggle control shows `key`, which is text, and a toggle control shows true or false"
        );
        assert!(
            numbers.problems[0]
                .message
                .ends_with("this choice shows a number, as its options are"),
            "{}",
            numbers.problems[0].message
        );
        assert_eq!((picked.revision, picked.replaced), (2, false));
        assert_eq!(boards.find(&s1, &song).unwrap().items.len(), 1);
    }

    /// A scene item `item` of one box whose camera is `camera`, held as the canvas holds it.
    fn scene_on(item: &str, camera: serde_json::Value) -> HeldItem {
        let HeldContent::Scene {
            nodes,
            bounds,
            models,
            ..
        } = held_scene(item).content
        else {
            panic!("a scene");
        };
        HeldItem {
            content: HeldContent::Scene {
                nodes,
                camera: Some(Box::new(serde_json::from_value(camera).unwrap())),
                orbit: None,
                size: None,
                background: None,
                ground: None,
                ambient: None,
                tonemapping: None,
                models,
                bounds,
            },
            ..held(item, "a")
        }
    }

    #[test]
    fn a_scenes_camera_names_numbers_its_state_declares_and_no_change_takes_one_away_while_it_does()
    {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                stated(
                    "Song",
                    state_of([("yaw", number(30.0)), ("mood", text("calm"))]),
                ),
                false,
            )
            .unwrap();

        let undeclared = boards
            .put_item(&s1, &song, scene_on("view", json!({"pitch": "tilt"})))
            .unwrap_err();
        let retyped = boards
            .put_item(
                &s1,
                &song,
                scene_on("view", json!({"target": [0, "mood", 0]})),
            )
            .unwrap_err();
        let put = boards
            .put_item(
                &s1,
                &song,
                scene_on("view", json!({"yaw": "yaw", "pitch": 10})),
            )
            .unwrap();
        let taken_away = boards
            .patch(
                &s1,
                &song,
                &[Change::State(BTreeMap::from([(id("yaw"), None)]))],
                vec![Ok(None)],
            )
            .unwrap_err();
        let retyped_name = boards
            .patch(
                &s1,
                &song,
                &[Change::State(BTreeMap::from([(
                    id("yaw"),
                    Some(text("left")),
                )]))],
                vec![Ok(None)],
            )
            .unwrap_err();

        assert_eq!(
            places(&undeclared),
            [("item.content.camera.pitch", Code::NoSuchState)]
        );
        assert_eq!(
            undeclared.problems[0].message,
            "the scene's camera follows `tilt`, which the board's state does not declare"
        );
        assert_eq!(
            places(&retyped),
            [("item.content.camera.target[1]", Code::BadDocument)]
        );
        assert_eq!((put.revision, put.replaced), (2, false));
        assert_eq!(places(&taken_away), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            taken_away.problems[0].message,
            "the change declares `yaw` no more, and the camera of the scene `view` follows it"
        );
        assert_eq!(
            retyped_name.problems[0].message,
            "the change makes `yaw` text, and the camera of the scene `view` follows a number"
        );
    }

    /// A scene item `item` of `nodes`, with no camera, as a put holds it.
    fn scene_of_nodes(item: &str, nodes: serde_json::Value) -> HeldItem {
        let HeldContent::Scene { bounds, models, .. } = held_scene(item).content else {
            panic!("a scene");
        };
        HeldItem {
            content: HeldContent::Scene {
                nodes: serde_json::from_value(nodes).unwrap(),
                camera: None,
                orbit: None,
                size: None,
                background: None,
                ground: None,
                ambient: None,
                tonemapping: None,
                models,
                bounds,
            },
            ..held(item, "a")
        }
    }

    #[test]
    fn a_scenes_nodes_name_numbers_and_clocks_its_board_declares_and_a_track_moves_no_field_that_names_one()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                Document {
                    tracks: serde_json::from_value(json!([
                        {"clock": "song", "item": "view", "shape": "crate", "property": "move", "keys": [[0, [0, 0, 0]]]},
                        {"clock": "song", "item": "view", "property": "yaw", "keys": [[0, 0], [4, 90]]}
                    ]))
                    .unwrap(),
                    ..clocked(
                        state_of([("x", number(1.0)), ("mood", text("calm"))]),
                        json!({"song": {"tempo": 60}}),
                    )
                },
                false,
            )
            .unwrap();
        let put_nodes = |boards: &mut Boards, nodes: serde_json::Value| {
            boards.put_item(&s1, &song, scene_of_nodes("view", nodes))
        };

        let undeclared = put_nodes(
            &mut boards,
            json!([{"box": [1, 1, 1], "move": [0, "lost", 0]}]),
        )
        .unwrap_err();
        assert_eq!(
            places(&undeclared),
            [("item.content.nodes[0].move[1]", Code::NoSuchState)]
        );
        let retyped =
            put_nodes(&mut boards, json!([{"light": "point", "strength": "mood"}])).unwrap_err();
        assert_eq!(
            places(&retyped),
            [("item.content.nodes[0].strength", Code::BadDocument)]
        );
        let tracked = put_nodes(
            &mut boards,
            json!([{"box": [1, 1, 1], "id": "crate", "move": ["x", 0, 0]}]),
        )
        .unwrap_err();
        assert_eq!(
            places(&tracked),
            [("item.content.nodes[0].move", Code::BadDocument)]
        );
        assert!(
            tracked.problems[0]
                .message
                .contains("a field a track moves names none"),
            "{}",
            tracked.problems[0].message
        );
        let no_clock = put_nodes(
            &mut boards,
            json!([{"model": symbios_canvas_protocol::ContentHash::of(b"m").as_str(),
                    "animation": {"name": "Walk", "clock": "drums"}}]),
        );
        assert!(no_clock.is_err(), "a clock the board lacks");
        let undoing = put_nodes(
            &mut boards,
            json!([{"box": [1, 1, 1], "id": "lid", "do": [{"set": {"open": true}}]}]),
        )
        .unwrap_err();
        assert_eq!(places(&undoing)[0].1, Code::NoSuchState, "{undoing:?}");
        // A node not moved by a track may name the value; then no change takes it away.
        put_nodes(
            &mut boards,
            json!([{"box": [1, 1, 1], "id": "lid", "move": ["x", 0, 0]}]),
        )
        .unwrap();
        let taken_away = boards
            .patch(
                &s1,
                &song,
                &[Change::State(BTreeMap::from([(id("x"), None)]))],
                vec![Ok(None)],
            )
            .unwrap_err();
        assert_eq!(
            taken_away.problems[0].message,
            "the change declares `x` no more, and a node of the scene `view` follows it"
        );
    }

    #[test]
    fn a_patch_may_declare_a_name_and_put_a_control_on_it_and_no_change_takes_away_a_name_a_control_shows()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards.make(&s1, &song, "Song").unwrap();
        let tempo = || {
            put_control(
                "tempo",
                json!({"kind": "slider", "value": "bpm", "min": 40, "max": 200}),
            )
        };
        let mut patch = |changes: Vec<(Change, Result<Option<HeldItem>, Failure>)>| {
            let (changes, kept): (Vec<Change>, Vec<_>) = changes.into_iter().unzip();
            boards.patch(&s1, &song, &changes, kept)
        };

        let declared_and_put =
            patch(vec![declare([("bpm", Some(number(90.0)))]), tempo()]).unwrap();
        let taken_away = patch(vec![declare([("bpm", None)])]).unwrap_err();
        let retyped = patch(vec![declare([("bpm", Some(text("fast")))])]).unwrap_err();
        // A put before the change that declares its value is a problem; the same put after it is not.
        let early = patch(vec![
            put_control(
                "go",
                json!({"kind": "button", "label": "Go", "value": "presses"}),
            ),
            declare([("presses", Some(number(0.0)))]),
            put_control(
                "go",
                json!({"kind": "button", "label": "Go", "value": "presses"}),
            ),
        ])
        .unwrap_err();
        let removed_first = patch(vec![
            (Change::Remove(id("tempo")), Ok(None)),
            declare([("bpm", None)]),
        ])
        .unwrap();

        assert_eq!(
            (declared_and_put.revision, declared_and_put.changed),
            (2, true)
        );
        assert_eq!(places(&taken_away), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            taken_away.problems[0].message,
            "the change declares `bpm` no more, and the slider control `tempo` shows it"
        );
        assert_eq!(places(&retyped), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            retyped.problems[0].message,
            "the change makes `bpm` text, and the slider control `tempo` shows a number"
        );
        assert_eq!(places(&early), [("changes[0]", Code::NoSuchState)]);
        assert_eq!(early.problems[0].item, Some(id("go")));
        assert_eq!((removed_first.revision, removed_first.changed), (3, true));
        let board = boards.find(&s1, &song).unwrap();
        assert!(board.items.is_empty() && board.state.is_empty());
    }

    #[test]
    fn a_layouts_pages_turn_on_a_number_the_board_declares_and_no_change_takes_it_away_or_retypes_it()
     {
        let mut boards = Boards::default();
        let (s1, deck) = (id("s1"), id("deck"));
        boards.make(&s1, &deck, "Deck").unwrap();
        let pages = || {
            layout(
                json!({"column": [{"pages": [{"item": "one"}, {"item": "two"}], "page": "slide"}]}),
            )
        };
        let mut patch = |changes: Vec<Change>| {
            let kept = kept(&changes);
            boards.patch(&s1, &deck, &changes, kept)
        };
        let state =
            |name: &str, start: Option<StateValue>| Change::State([(id(name), start)].into());

        patch(vec![put("one"), put("two")]).unwrap();
        let undeclared = patch(vec![Change::Layout(Some(pages()))]).unwrap_err();
        let text_first = patch(vec![
            state("slide", Some(text("first"))),
            Change::Layout(Some(pages())),
        ])
        .unwrap_err();
        let laid_out = patch(vec![
            state("slide", Some(number(0.0))),
            Change::Layout(Some(pages())),
        ])
        .unwrap();
        let taken_away = patch(vec![state("slide", None)]).unwrap_err();
        let retyped = patch(vec![state("slide", Some(text("first")))]).unwrap_err();
        let renumbered = patch(vec![state("slide", Some(number(1.0)))]).unwrap();
        // Once the items of its pages are removed, the pages node goes from the layout, and its name may go too.
        let emptied = patch(vec![
            Change::Remove(id("one")),
            Change::Remove(id("two")),
            state("slide", None),
        ])
        .unwrap();
        let undeclared_set = boards
            .set_layout(
                &s1,
                &deck,
                Some(layout(
                    json!({"pages": [{"item": "ghost"}], "page": "slide"}),
                )),
            )
            .unwrap_err();

        assert_eq!(places(&undeclared), [("changes[0]", Code::NoSuchState)]);
        assert_eq!(
            undeclared.problems[0].message,
            "the pages node at layout.column[0] turns on `slide`, which the board's state does not declare"
        );
        assert_eq!(places(&text_first), [("changes[1]", Code::BadDocument)]);
        assert_eq!((laid_out.revision, renumbered.revision), (3, 4));
        assert_eq!(places(&taken_away), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            taken_away.problems[0].message,
            "the change declares `slide` no more, and the pages node at layout.column[0] turns on it"
        );
        assert_eq!(places(&retyped), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            retyped.problems[0].message,
            "the change makes `slide` text, and the pages node at layout.column[0] turns on it, which is a number"
        );
        assert_eq!((emptied.revision, emptied.changed), (5, true));
        let board = boards.find(&s1, &deck).unwrap();
        assert!(board.layout.is_none() && board.state.is_empty() && board.items.is_empty());
        // A layout of a board without the item it names is refused for the item first.
        assert_eq!(undeclared_set.code, Code::BadLayout);
    }

    #[test]
    fn no_change_takes_away_or_retypes_a_name_an_action_a_key_or_a_when_uses_and_a_put_meets_the_state()
     {
        let mut boards = Boards::default();
        let (s1, deck) = (id("s1"), id("deck"));
        let actions = |wire: serde_json::Value| -> Vec<symbios_canvas_protocol::Action> {
            serde_json::from_value(wire).unwrap()
        };
        let with_do = |item: &str, wire: serde_json::Value| HeldItem {
            actions: actions(wire),
            ..held(item, "words")
        };
        let keys: Keys =
            serde_json::from_value(json!({"ArrowRight": [{"step": "slide", "max": 3}]})).unwrap();
        let when: Vec<When> = serde_json::from_value(
            json!([{"changes": "mode", "do": [{"send": "moved", "values": ["note"]}]}]),
        )
        .unwrap();
        boards
            .apply(
                &s1,
                &deck,
                Document {
                    keys,
                    when,
                    ..stated(
                        "Deck",
                        state_of([
                            ("slide", number(0.0)),
                            ("mode", text("a")),
                            ("note", text("")),
                            ("seen", StateValue::Bool(false)),
                            ("free", number(1.0)),
                        ]),
                    )
                },
                false,
            )
            .unwrap();
        boards
            .put_item(&s1, &deck, with_do("intro", json!([{"toggle": "seen"}])))
            .unwrap();
        let mut patch = |changes: Vec<Change>| {
            let kept = kept(&changes);
            boards.patch(&s1, &deck, &changes, kept)
        };
        let state =
            |name: &str, start: Option<StateValue>| Change::State([(id(name), start)].into());

        let by_key = patch(vec![state("slide", None)]).unwrap_err();
        let by_when = patch(vec![state("mode", Some(number(1.0)))]).unwrap_err();
        let by_send = patch(vec![state("note", None)]).unwrap_err();
        let by_item = patch(vec![state("seen", Some(text("yes")))]).unwrap_err();
        let unused = patch(vec![state("free", None)]).unwrap();
        // Once the item is removed, nothing uses `seen` any more.
        let removed_first = patch(vec![Change::Remove(id("intro")), state("seen", None)]).unwrap();
        let undeclared = boards
            .put_item(&s1, &deck, with_do("go", json!([{"step": "ghost"}])))
            .unwrap_err();
        let retyped_use = boards
            .put_item(&s1, &deck, with_do("go", json!([{"toggle": "slide"}])))
            .unwrap_err();

        assert_eq!(places(&by_key), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            by_key.problems[0].message,
            "the change declares `slide` no more, and the key `ArrowRight`, at keys.ArrowRight[0] names it"
        );
        assert_eq!(places(&by_when), [("changes[0]", Code::BadDocument)]);
        assert!(
            by_when.problems[0].message.starts_with(
                "the change makes `mode` a number, and the `when` at when[0] names it as it is"
            ),
            "{}",
            by_when.problems[0].message
        );
        assert_eq!(places(&by_send), [("changes[0]", Code::BadDocument)]);
        assert_eq!(places(&by_item), [("changes[0]", Code::BadDocument)]);
        assert!(by_item.problems[0].message.contains("the item `intro`"));
        assert_eq!((unused.changed, removed_first.changed), (true, true));
        assert_eq!(places(&undeclared), [("item.do", Code::NoSuchState)]);
        assert_eq!(places(&retyped_use), [("item.do", Code::BadDocument)]);
        let board = boards.find(&s1, &deck).unwrap();
        assert_eq!(board.items.len(), 0);
        assert_eq!(board.keys.0.len(), 1);
        assert_eq!(board.when.len(), 1);
    }

    #[test]
    fn no_change_takes_away_or_retypes_a_name_an_expression_reads_and_a_put_or_a_layout_meets_the_state()
     {
        let mut boards = Boards::default();
        let (s1, deck) = (id("s1"), id("deck"));
        let live = |item: &str, wire: serde_json::Value| HeldItem {
            live: serde_json::from_value(wire).unwrap(),
            ..held(item, "words")
        };
        boards
            .apply(
                &s1,
                &deck,
                stated(
                    "Deck",
                    state_of([
                        ("on", StateValue::Bool(false)),
                        ("count", number(0.0)),
                        ("step", number(1.0)),
                        ("wide", StateValue::Bool(true)),
                        ("free", number(1.0)),
                    ]),
                ),
                false,
            )
            .unwrap();
        boards
            .put_item(&s1, &deck, live("note", json!({"shown": {"value": "on"}})))
            .unwrap();
        boards
            .put_item(
                &s1,
                &deck,
                HeldItem {
                    actions: serde_json::from_value(
                        json!([{"set": {"count": {"add": [{"value": "count"}, {"value": "step"}]}}}]),
                    )
                    .unwrap(),
                    ..held("go", "words")
                },
            )
            .unwrap();
        boards
            .set_layout(
                &s1,
                &deck,
                Some(
                    serde_json::from_value(json!({"column": [
                        {"item": "note"},
                        {"item": "go", "live": {"shown": {"value": "wide"}}}
                    ]}))
                    .unwrap(),
                ),
            )
            .unwrap();
        let mut patch = |changes: Vec<Change>| {
            let kept = kept(&changes);
            boards.patch(&s1, &deck, &changes, kept)
        };
        let state =
            |name: &str, start: Option<StateValue>| Change::State([(id(name), start)].into());

        let by_live = patch(vec![state("on", None)]).unwrap_err();
        let by_set = patch(vec![state("step", Some(text("one")))]).unwrap_err();
        let by_node = patch(vec![state("wide", None)]).unwrap_err();
        let retyped_by_node = patch(vec![state("wide", Some(number(1.0)))]).unwrap_err();
        let unused = patch(vec![state("free", None)]).unwrap();
        // Once the item is removed, which takes it out of the layout, nothing reads `wide` any more.
        let removed_first = patch(vec![Change::Remove(id("go")), state("wide", None)]).unwrap();
        let undeclared = boards
            .put_item(
                &s1,
                &deck,
                live("ghost", json!({"shown": {"value": "ghost"}})),
            )
            .unwrap_err();
        let mistyped = boards
            .put_item(
                &s1,
                &deck,
                live("tally", json!({"title": {"value": "count"}})),
            )
            .unwrap_err();
        let set_mistyped = boards
            .put_item(
                &s1,
                &deck,
                HeldItem {
                    actions: serde_json::from_value(json!([{"set": {"on": {"value": "count"}}}]))
                        .unwrap(),
                    ..held("again", "words")
                },
            )
            .unwrap_err();
        let node_undeclared = boards
            .set_layout(
                &s1,
                &deck,
                Some(
                    serde_json::from_value(
                        json!({"item": "note", "live": {"shown": {"value": "ghost"}}}),
                    )
                    .unwrap(),
                ),
            )
            .unwrap_err();

        assert_eq!(places(&by_live), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            by_live.problems[0].message,
            "the change declares `on` no more, and the live `shown` of the item `note` names it"
        );
        assert_eq!(places(&by_set), [("changes[0]", Code::BadDocument)]);
        assert!(
            by_set.problems[0].message.contains("the item `go`"),
            "{}",
            by_set.problems[0].message
        );
        assert_eq!(places(&by_node), [("changes[0]", Code::BadDocument)]);
        assert_eq!(
            by_node.problems[0].message,
            "the change declares `wide` no more, and the `shown` of the node at layout.column[1] reads it"
        );
        assert_eq!(
            places(&retyped_by_node),
            [("changes[0]", Code::BadDocument)]
        );
        assert_eq!((unused.changed, removed_first.changed), (true, true));
        assert_eq!(
            places(&undeclared),
            [("item.live.shown", Code::NoSuchState)]
        );
        assert_eq!(places(&mistyped), [("item.live.title", Code::BadDocument)]);
        assert_eq!(places(&set_mistyped), [("item.do", Code::BadDocument)]);
        assert_eq!(
            node_undeclared.code,
            Code::NoSuchState,
            "{node_undeclared:?}"
        );
        let board = boards.find(&s1, &deck).unwrap();
        assert_eq!(
            board
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["note"]
        );
    }

    #[test]
    fn a_put_or_a_layout_that_gives_a_live_expression_to_a_property_a_track_moves_is_refused_and_no_other()
     {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let live = |item: &str, wire: serde_json::Value| HeldItem {
            live: serde_json::from_value(wire).unwrap(),
            ..held(item, "words")
        };
        let layout = |wire: serde_json::Value| -> Option<Node> {
            Some(serde_json::from_value(wire).unwrap())
        };
        let part_shown = |node: &str| {
            layout(json!({"column": [
                {"id": node, "column": [{"item": "label"}], "live": {"shown": {"value": "on"}}}
            ]}))
        };
        boards
            .apply(
                &s1,
                &song,
                Document {
                    items: vec![held("label", "words")],
                    layout: layout(json!({"column": [{"id": "part", "column": [{"item": "label"}]}]})),
                    tracks: serde_json::from_value(json!([
                        {"clock": "song", "item": "label", "property": "title", "keys": [[0, "one"], [4, "two"]]},
                        {"clock": "song", "node": "part", "property": "shown", "keys": [[0, true], [4, false]]}
                    ]))
                    .unwrap(),
                    ..clocked(
                        state_of([("on", StateValue::Bool(true)), ("name", text("x"))]),
                        json!({"song": {"tempo": 60}}),
                    )
                },
                false,
            )
            .unwrap();
        let titled = || live("label", json!({"title": {"value": "name"}}));

        // A live `title` beside the track of the item's title: refused at the property, by a put and in a patch.
        let refused = boards.put_item(&s1, &song, titled()).unwrap_err();
        assert_eq!(places(&refused), [("item.live.title", Code::BadDocument)]);
        assert!(
            refused.problems[0]
                .message
                .contains("a track of the board's document moves the property `title`"),
            "{}",
            refused.problems[0].message
        );
        let patched = boards
            .patch(&s1, &song, &[put("label")], vec![Ok(Some(titled()))])
            .unwrap_err();
        assert_eq!(places(&patched), [("changes[0]", Code::BadDocument)]);
        // A live `shown` of the item, which no track moves, is taken.
        boards
            .put_item(&s1, &song, live("label", json!({"shown": {"value": "on"}})))
            .unwrap();

        // A live `shown` of the node `part`, whose `shown` a track moves: refused, by a layout and in a patch.
        let laid = boards
            .set_layout(&s1, &song, part_shown("part"))
            .unwrap_err();
        assert_eq!(laid.code, Code::BadLayout, "{laid:?}");
        assert!(laid.message.contains("the node `part`"), "{}", laid.message);
        let patched = boards
            .patch(
                &s1,
                &song,
                &[Change::Layout(part_shown("part"))],
                vec![Ok(None)],
            )
            .unwrap_err();
        assert_eq!(places(&patched), [("changes[0]", Code::BadLayout)]);
        // The same on a node no track moves is taken.
        boards.set_layout(&s1, &song, part_shown("other")).unwrap();
    }

    #[test]
    fn the_persons_changes_make_no_revision_and_are_written_at_most_four_times_a_second() {
        let dir = TestDir::new("boards-values-person");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        let file = path.join("s1").join("song").join("state.json");
        let on_disk = || -> Option<State> {
            let written: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).ok()?).unwrap();
            Some(serde_json::from_value(written["values"].clone()).unwrap())
        };
        let bpm = |value: f64| state_of([("bpm", number(value))]);
        let start = Instant::now();
        let at = |millis: u64| start + Duration::from_millis(millis);

        let changed = boards
            .operate(Source::Person, &s1, &song, &bpm(100.0))
            .unwrap();
        let again = boards
            .operate(Source::StandIn, &s1, &song, &bpm(100.0))
            .unwrap();
        let undeclared = boards
            .operate(
                Source::Person,
                &s1,
                &song,
                &state_of([("tempo", number(1.0))]),
            )
            .unwrap_err();
        let before = on_disk();
        boards.save_values(at(0));
        let first = on_disk();
        boards
            .operate(Source::Person, &s1, &song, &bpm(110.0))
            .unwrap();
        boards.save_values(at(100));
        boards
            .operate(Source::Person, &s1, &song, &bpm(120.0))
            .unwrap();
        boards.save_values(at(200));
        let held = (on_disk(), boards.due());
        boards.save_values(at(250));
        let due = (on_disk(), boards.has_unsaved(), boards.due());
        boards
            .operate(Source::Person, &s1, &song, &bpm(130.0))
            .unwrap();
        boards.save_at_exit();

        assert!(changed && !again);
        assert_eq!(places(&undeclared), [("values.tempo", Code::NoSuchState)]);
        let board = boards.find(&s1, &song).unwrap();
        assert_eq!(board.revision, 1, "a change by the person is no revision");
        assert_eq!(
            before, None,
            "a change writes nothing itself, and the starting values need no file"
        );
        assert_eq!(first, Some(bpm(100.0)));
        assert_eq!(held, (Some(bpm(100.0)), Some(at(250))));
        assert_eq!(due, (Some(bpm(120.0)), false, None));
        assert_eq!(
            on_disk(),
            Some(bpm(130.0)),
            "the canvas's end writes the last change"
        );
    }

    #[test]
    fn the_persons_changes_held_back_wake_the_canvas_when_they_are_due() {
        use std::sync::mpsc;

        use bevy::prelude::{App, Last};

        let dir = TestDir::new("boards-values-person-wake");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards
            .apply(
                &s1,
                &song,
                stated("Song", state_of([("bpm", number(90.0))])),
                false,
            )
            .unwrap();
        let (wake, wakes) = mpsc::channel();
        let mut app = App::new();
        app.insert_resource(boards)
            .insert_resource(Waker::Headless(wake))
            .add_systems(Last, keep_values);
        let set = |app: &mut App, value: f64| {
            app.world_mut()
                .resource_mut::<Boards>()
                .operate(
                    Source::Person,
                    &s1,
                    &song,
                    &state_of([("bpm", number(value))]),
                )
                .unwrap();
            app.update();
        };

        set(&mut app, 100.0);
        let written = app.world().resource::<Boards>().has_unsaved();
        let started = Instant::now();
        set(&mut app, 110.0);
        let held = app.world().resource::<Boards>().has_unsaved();
        let woken = wakes.recv_timeout(Duration::from_secs(10));
        let waited = started.elapsed();
        app.update();

        assert!(
            !written,
            "the first change is written at the end of its frame"
        );
        assert!(held, "the next, within a quarter of a second, waits");
        assert!(woken.is_ok(), "an idle canvas is woken when it is due");
        assert!(waited >= WRITE_EVERY / 2, "not at once: {waited:?}");
        assert!(!app.world().resource::<Boards>().has_unsaved());
        let file = path.join("s1").join("song").join("state.json");
        let kept: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(kept["values"], json!({"bpm": 110}));
    }

    /// A note of `by` with `text` at `spot`, of the item `item` and the pixel `point`, answering `to`.
    fn note_at(
        boards: &mut Boards,
        by: Source,
        (item, point): (Option<&str>, Option<[u32; 2]>),
        to: Option<u64>,
    ) -> Result<Note, Failure> {
        boards.add_note(
            &id("s1"),
            &id("review"),
            by,
            "Less shine here.".into(),
            Spot {
                item: item.map(id),
                point,
                ..Spot::default()
            },
            to,
        )
    }

    /// A board `review` of a text `intro` and an image `photo` of 320 by 200 pixels.
    fn review(boards: &mut Boards) {
        let mut photo = picture("photo");
        if let HeldContent::Image { width, height, .. } = &mut photo.content {
            (*width, *height) = (320, 200);
        }
        boards
            .apply(
                &id("s1"),
                &id("review"),
                document("Review", vec![held("intro", "a"), photo], None),
                false,
            )
            .unwrap();
    }

    /// A note as a test reads it: its number, its writer, and its place, item and point.
    type Noted = (u64, Source, Option<String>, Option<[u32; 2]>);

    /// The numbers, the writers and the places of the review board's notes, oldest first.
    fn noted(boards: &Boards) -> Vec<Noted> {
        boards
            .find(&id("s1"), &id("review"))
            .unwrap()
            .notes
            .list
            .iter()
            .map(|note| {
                (
                    note.note,
                    note.by,
                    note.item.as_ref().map(ToString::to_string),
                    note.point,
                )
            })
            .collect()
    }

    #[test]
    fn notes_are_numbered_from_1_kept_across_a_restart_and_a_number_removed_is_never_given_again() {
        let dir = TestDir::new("boards-notes");
        let path = dir.join("boards");
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            review(&mut boards);
            let first = note_at(
                &mut boards,
                Source::Person,
                (Some("photo"), Some([240, 160])),
                None,
            )
            .unwrap();
            let second = note_at(&mut boards, Source::Agent, (None, None), Some(1)).unwrap();
            let third = note_at(&mut boards, Source::Agent, (Some("intro"), None), None).unwrap();
            assert_eq!((first.note, second.note, third.note), (1, 2, 3));
            assert_eq!(
                second.spot(),
                first.spot(),
                "an answer takes the place of the note it answers"
            );
            let removed = boards
                .remove_note(&id("s1"), &id("review"), 3, Source::Agent)
                .unwrap();
            assert!(removed.removed);
            assert_eq!(
                boards.find(&id("s1"), &id("review")).unwrap().revision,
                1,
                "a note makes no revision"
            );
        }

        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let next = note_at(&mut boards, Source::StandIn, (Some("intro"), None), None).unwrap();
        let listed = boards.note_list(&id("s1"), &id("review")).unwrap();

        assert_eq!(next.note, 4, "3 was removed, and is not given again");
        assert_eq!(
            noted(&boards),
            [
                (1, Source::Person, Some("photo".into()), Some([240, 160])),
                (2, Source::Agent, Some("photo".into()), Some([240, 160])),
                (4, Source::StandIn, Some("intro".into()), None),
            ],
            "kept across the restart, oldest first"
        );
        let wire = serde_json::to_value(&listed).unwrap();
        assert_eq!(wire["notes"][1]["to"], 1);
        assert_eq!(wire["notes"][0]["by"], "person");
        assert_eq!(wire["notes"][2]["by"], "stand_in");
    }

    #[test]
    fn a_notes_own_shape_is_checked_before_its_board() {
        let mut boards = Boards::default();
        let on = |boards: &mut Boards, text: &str, spot: (Option<&str>, Option<[u32; 2]>), to| {
            boards
                .add_note(
                    &id("s1"),
                    &id("missing"),
                    Source::Agent,
                    text.into(),
                    Spot {
                        item: spot.0.map(id),
                        point: spot.1,
                        ..Spot::default()
                    },
                    to,
                )
                .unwrap_err()
        };

        let blank = on(&mut boards, " \n\t", (None, Some([1, 1])), Some(1));
        let long = on(
            &mut boards,
            &"a".repeat(symbios_canvas_protocol::MAX_NOTE_BYTES + 1),
            (None, Some([1, 1])),
            None,
        );
        let unplaced = on(&mut boards, "a", (None, Some([1, 1])), None);
        let answer_placed = on(&mut boards, "a", (Some("photo"), None), Some(1));
        let at_the_cap = on(
            &mut boards,
            &"é".repeat(symbios_canvas_protocol::MAX_NOTE_BYTES / 2),
            (None, None),
            Some(9),
        );

        assert_eq!(blank.code, Code::BadContent, "blank, before all else");
        assert_eq!(long.code, Code::TooLarge, "{}", long.message);
        assert_eq!(unplaced.code, Code::BadRequest, "a point without an item");
        assert_eq!(
            answer_placed.code,
            Code::BadRequest,
            "an answer with a place of its own"
        );
        assert_eq!(
            at_the_cap.code,
            Code::NoSuchBoard,
            "4,096 bytes are within the cap, and the board comes next"
        );
    }

    #[test]
    fn what_a_note_names_is_checked_before_the_boards_cap_and_a_full_board_takes_no_more() {
        let mut boards = Boards::default();
        review(&mut boards);
        for _ in 0..MAX_NOTES {
            note_at(&mut boards, Source::Agent, (None, None), None).unwrap();
        }

        let answers_none =
            note_at(&mut boards, Source::Agent, (None, None), Some(999)).unwrap_err();
        let no_item = note_at(&mut boards, Source::Agent, (Some("gone"), None), None).unwrap_err();
        let not_image = note_at(
            &mut boards,
            Source::Agent,
            (Some("intro"), Some([0, 0])),
            None,
        )
        .unwrap_err();
        let past = note_at(
            &mut boards,
            Source::Agent,
            (Some("photo"), Some([320, 10])),
            None,
        )
        .unwrap_err();
        let full = note_at(
            &mut boards,
            Source::Agent,
            (Some("photo"), Some([319, 199])),
            None,
        )
        .unwrap_err();
        let full_answer = note_at(&mut boards, Source::Agent, (None, None), Some(1)).unwrap_err();

        assert_eq!(
            (answers_none.code, answers_none.message.as_str()),
            (Code::NoSuchNote, "board `review` has no note 999")
        );
        assert_eq!(no_item.code, Code::NoSuchItem);
        assert_eq!(not_image.code, Code::BadContent, "{}", not_image.message);
        assert!(
            not_image.message.contains("is a text"),
            "{}",
            not_image.message
        );
        assert_eq!(past.code, Code::BadContent);
        assert!(
            past.message.contains("an image of 320 by 200 pixels")
                && past.hint.contains("[319, 199]"),
            "{past:?}"
        );
        assert_eq!(
            full.code,
            Code::TooLarge,
            "the last pixel is in, and the cap comes last"
        );
        assert_eq!(full_answer.code, Code::TooLarge);
        assert_eq!(noted(&boards).len(), MAX_NOTES);
    }

    #[test]
    fn a_note_at_a_point_of_a_scene_names_a_node_the_scene_has_and_one_on_any_other_item_is_refused()
     {
        let mut boards = Boards::default();
        review(&mut boards);
        boards
            .put_item(
                &id("s1"),
                &id("review"),
                held_scene_of(
                    "stage",
                    serde_json::json!([{"id": "shelf", "group": [{"id": "lamp", "box": [1, 1, 1]}]}]),
                    BTreeMap::new(),
                ),
            )
            .unwrap();
        let at = |boards: &mut Boards, item: &str, node: Option<&str>| {
            boards.add_note(
                &id("s1"),
                &id("review"),
                Source::Agent,
                "Brighter here.".into(),
                Spot {
                    item: Some(id(item)),
                    at: Some([0.5, 0.25, -0.5]),
                    node: node.map(id),
                    ..Spot::default()
                },
                None,
            )
        };

        let inner = at(&mut boards, "stage", Some("lamp")).unwrap();
        let free = at(&mut boards, "stage", None).unwrap();
        let no_node = at(&mut boards, "stage", Some("chair")).unwrap_err();
        let not_scene = at(&mut boards, "photo", None).unwrap_err();
        // A point past a scene's numbers, which no pin could show: past 32-bit floats, or past what a `move` may be.
        let past = |boards: &mut Boards, point: [f64; 3]| {
            boards
                .add_note(
                    &id("s1"),
                    &id("review"),
                    Source::Agent,
                    "Far away.".into(),
                    Spot {
                        item: Some(id("stage")),
                        at: Some(point),
                        node: Some(id("lamp")),
                        ..Spot::default()
                    },
                    None,
                )
                .unwrap_err()
        };
        let beyond = past(&mut boards, [0.0, 1e39, 0.0]);
        assert_eq!(
            (beyond.code, beyond.message.as_str()),
            (
                Code::BadContent,
                "a note's `at` holds 1000000000000000000000000000000000000000, and a point of a scene is at most \
                 1,000,000 in magnitude on each axis"
            )
        );
        assert_eq!(
            past(&mut boards, [0.0, 0.0, -1_000_000.5]).code,
            Code::BadContent
        );

        assert_eq!(
            (inner.at, inner.node.as_ref().map(Id::as_str)),
            (Some([0.5, 0.25, -0.5]), Some("lamp")),
            "a node inside a group is the scene's too"
        );
        assert_eq!((free.at, free.node), (Some([0.5, 0.25, -0.5]), None));
        assert_eq!(inner.spot().at, Some([0.5, 0.25, -0.5]));
        assert_eq!(
            (no_node.code, no_node.message.as_str()),
            (
                Code::BadContent,
                "scene `stage` of board `review` has no node `chair`, the node a note's `at` is in"
            )
        );
        assert_eq!(not_scene.code, Code::BadContent);
        assert_eq!(
            not_scene.message,
            "item `photo` of board `review` is an image, and a note's `at` is a point of a scene"
        );
        assert_eq!(noted(&boards).len(), 2);
    }

    #[test]
    fn a_board_that_gave_the_last_number_a_note_takes_takes_no_more() {
        let mut boards = Boards::default();
        review(&mut boards);
        boards.boards[0].notes.next = LAST_NOTE;

        let last = note_at(&mut boards, Source::Agent, (None, None), None).unwrap();
        let past = note_at(&mut boards, Source::Agent, (None, None), None).unwrap_err();

        assert_eq!(last.note, LAST_NOTE);
        assert_eq!(past.code, Code::TooLarge, "{}", past.message);
        assert_eq!(noted(&boards).len(), 1, "nothing is taken past it");
    }

    #[test]
    fn a_document_that_drops_an_item_leaves_its_notes_which_are_on_it_again_when_it_comes_back() {
        let mut boards = Boards::default();
        review(&mut boards);
        note_at(
            &mut boards,
            Source::Person,
            (Some("photo"), Some([10, 20])),
            None,
        )
        .unwrap();
        note_at(&mut boards, Source::Person, (None, None), None).unwrap();
        let before = noted(&boards);

        let dropped = boards
            .apply(
                &id("s1"),
                &id("review"),
                document("Review", vec![held("intro", "a")], None),
                false,
            )
            .unwrap();
        let after_drop = noted(&boards);
        let changes = [put("other")];
        let patched = boards
            .patch(&id("s1"), &id("review"), &changes, kept(&changes))
            .unwrap();
        review(&mut boards);

        assert!(dropped.changed && patched.changed, "both make revisions");
        assert_eq!(after_drop, before, "the note on the dropped item stays");
        assert_eq!(noted(&boards), before);
        let board = boards.find(&id("s1"), &id("review")).unwrap();
        assert!(
            board.items.iter().any(|held| held.id == id("photo")),
            "the item is back"
        );
        assert_eq!(board.revision, 4);
    }

    #[test]
    fn removing_a_board_removes_its_notes_and_a_board_made_anew_numbers_from_1() {
        let dir = TestDir::new("boards-notes-remove");
        let path = dir.join("boards");
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        review(&mut boards);
        note_at(&mut boards, Source::Person, (None, None), None).unwrap();
        note_at(&mut boards, Source::Person, (None, None), None).unwrap();

        boards.remove(&id("s1"), &id("review")).unwrap();
        review(&mut boards);
        let anew = note_at(&mut boards, Source::Agent, (None, None), None).unwrap();

        assert_eq!(anew.note, 1);
        drop(boards);
        let reopened = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(noted(&reopened), [(1, Source::Agent, None, None)]);
    }

    #[test]
    fn the_agent_removes_only_its_own_notes_and_the_person_any() {
        let mut boards = Boards::default();
        review(&mut boards);
        note_at(&mut boards, Source::Person, (None, None), None).unwrap();
        note_at(&mut boards, Source::StandIn, (None, None), None).unwrap();
        note_at(&mut boards, Source::Agent, (None, None), Some(1)).unwrap();
        let remove =
            |boards: &mut Boards, note, by| boards.remove_note(&id("s1"), &id("review"), note, by);

        let persons = remove(&mut boards, 1, Source::Agent).unwrap_err();
        let stand_ins = remove(&mut boards, 2, Source::Agent).unwrap_err();
        let gone = remove(&mut boards, 9, Source::Agent).unwrap();
        let own = remove(&mut boards, 3, Source::Agent).unwrap();
        let by_the_person = remove(&mut boards, 2, Source::Person).unwrap();

        assert_eq!(persons.code, Code::BadRequest);
        assert_eq!(
            persons.message,
            "note 1 of board `review` is the person's: the person's words are theirs, and only the person removes \
             them, in the window"
        );
        assert_eq!(
            persons.hint,
            "answer it with a note of your own, with `canvas note add review --to 1`"
        );
        assert_eq!(stand_ins.code, Code::BadRequest);
        assert!(!gone.removed, "a note that is not there is no failure");
        assert!(own.removed && by_the_person.removed);
        assert_eq!(noted(&boards), [(1, Source::Person, None, None)]);
        let missing = boards.note_list(&id("s1"), &id("other")).unwrap_err();
        assert_eq!(missing.code, Code::NoSuchBoard);
    }

    #[test]
    fn a_note_the_disk_cannot_keep_changes_nothing_and_fails() {
        let dir = TestDir::new("boards-notes-full");
        let path = dir.join("boards");
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        review(&mut boards);
        note_at(&mut boards, Source::Agent, (None, None), None).unwrap();
        // A file where the board's directory belongs: no note can be written there.
        let board_dir = path.join("s1").join("review");
        fs::remove_dir_all(&board_dir).unwrap();
        fs::write(&board_dir, b"in the way").unwrap();

        let written = note_at(&mut boards, Source::Person, (None, None), None).unwrap_err();
        let removed = boards
            .remove_note(&id("s1"), &id("review"), 1, Source::Agent)
            .unwrap_err();

        assert_eq!((written.code, removed.code), (Code::Io, Code::Io));
        assert_eq!(
            noted(&boards),
            [(1, Source::Agent, None, None)],
            "as they were"
        );
        assert_eq!(boards.find(&id("s1"), &id("review")).unwrap().notes.next, 2);
    }

    #[test]
    fn a_pick_of_the_pair_holds_for_its_revision_and_a_new_revision_a_restart_or_a_board_made_anew_has_none()
     {
        let dir = TestDir::new("boards-rated");
        let path = dir.join("boards");
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let (s1, plan) = (id("s1"), id("plan"));
        boards.make(&s1, &plan, "The plan").unwrap();

        let first = boards.rate(&s1, &plan, true).unwrap();
        let again = boards.rate(&s1, &plan, true).unwrap();
        let changed = boards.rate(&s1, &plan, false).unwrap();
        let held = boards.find(&s1, &plan).unwrap().rated;
        boards.make(&s1, &plan, "The plan, v2").unwrap();
        let next = boards.find(&s1, &plan).unwrap().rated;
        let at_two = boards.rate(&s1, &plan, false).unwrap();
        drop(boards);
        let mut reopened = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let restarted = reopened.find(&s1, &plan).unwrap().rated;
        reopened.rate(&s1, &plan, true).unwrap();
        reopened.remove(&s1, &plan).unwrap();
        reopened.make(&s1, &plan, "The plan").unwrap();
        let remade = reopened.find(&s1, &plan).unwrap().rated;
        let missing = reopened.rate(&s1, &id("other"), true).unwrap_err();

        assert_eq!(
            (first, again, changed),
            (Some(1), None, Some(1)),
            "the same pick again changes nothing, the other one does"
        );
        assert_eq!(held, Some(false));
        assert_eq!((next, at_two), (None, Some(2)), "a new revision has none");
        assert_eq!(
            (restarted, remade),
            (None, None),
            "nor does a restart, or a board made anew"
        );
        assert_eq!(missing.code, Code::NoSuchBoard);
    }

    /// A feed of the id `item`, with its field when `chat`.
    fn feed(item: &str, chat: bool) -> HeldItem {
        serde_json::from_value(
            serde_json::json!({"id": item, "content": {"kind": "feed", "chat": chat}}),
        )
        .unwrap()
    }

    /// Applies the board `talk` of a feed `chat` and a text `intro`.
    fn talk(boards: &mut Boards) {
        boards
            .apply(
                &id("s1"),
                &id("talk"),
                document("Talk", vec![feed("chat", true), held("intro", "a")], None),
                false,
            )
            .unwrap();
    }

    /// A line of the words `text`, one plain span.
    fn line(text: &str) -> Vec<Span> {
        vec![Span::plain(text)]
    }

    /// The numbers, the writers and the words of the feed `chat` of the board `talk`, oldest first.
    fn entries(boards: &Boards) -> Vec<(u64, Source, String)> {
        boards
            .find(&id("s1"), &id("talk"))
            .unwrap()
            .feeds
            .get(&id("chat"))
            .map(|feed| {
                feed.entries
                    .iter()
                    .map(|entry| (entry.entry, entry.by, entry.spans[0].text.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_feeds_entries_are_numbered_from_1_kept_beside_the_board_across_a_restart_and_capped_oldest_first()
     {
        let dir = TestDir::new("boards-feeds");
        let path = dir.join("boards");
        let (s1, talk_id, chat) = (id("s1"), id("talk"), id("chat"));
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            talk(&mut boards);
            let first = boards
                .say(&s1, &talk_id, &chat, Source::Agent, line("Ship it?"))
                .unwrap();
            let second = boards
                .say(&s1, &talk_id, &chat, Source::Person, line("Yes."))
                .unwrap();
            assert_eq!((first, second), (1, 2));
            assert_eq!(
                boards.find(&s1, &talk_id).unwrap().revision,
                1,
                "an entry makes no revision"
            );
            let got = boards.get(&s1, &talk_id, None).unwrap();
            assert_eq!(
                serde_json::to_value(&got.items[0].content).unwrap(),
                serde_json::json!({"kind": "feed", "chat": true, "entries": 2}),
                "`board_get` counts the entries"
            );
            assert_eq!(
                serde_json::to_value(&got.items[1].content).unwrap()["kind"],
                "text"
            );
            assert!(
                matches!(
                    boards.find(&s1, &talk_id).unwrap().items[0].content,
                    HeldContent::Feed { entries: None, .. }
                ),
                "the board holds no count, so that the same document is the same board"
            );
        }

        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(
            entries(&boards),
            [
                (1, Source::Agent, "Ship it?".to_owned()),
                (2, Source::Person, "Yes.".to_owned())
            ],
            "read back after the restart"
        );
        for number in 3..=MAX_FEED_ENTRIES as u64 + 2 {
            boards
                .say(
                    &s1,
                    &talk_id,
                    &chat,
                    Source::StandIn,
                    line(&number.to_string()),
                )
                .unwrap();
        }
        let kept = entries(&boards);
        assert_eq!(kept.len(), MAX_FEED_ENTRIES, "the oldest went");
        assert_eq!(kept[0].0, 3);
        assert_eq!(kept.last().unwrap().0, MAX_FEED_ENTRIES as u64 + 2);
        drop(boards);
        let boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(entries(&boards), kept, "as kept on disk");
    }

    #[test]
    fn a_document_applied_with_or_without_the_feed_leaves_its_entries_and_removing_the_board_takes_them()
     {
        let dir = TestDir::new("boards-feeds-apply");
        let path = dir.join("boards");
        let (s1, talk_id, chat) = (id("s1"), id("talk"), id("chat"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        talk(&mut boards);
        boards
            .say(&s1, &talk_id, &chat, Source::Agent, line("One"))
            .unwrap();
        // The same document again is no change; one without the feed, and one with it back, are.
        talk(&mut boards);
        assert_eq!(boards.find(&s1, &talk_id).unwrap().revision, 1);
        boards
            .apply(
                &s1,
                &talk_id,
                document("Talk", vec![held("intro", "b")], None),
                false,
            )
            .unwrap();
        assert_eq!(entries(&boards).len(), 1, "kept while no item shows them");
        assert_eq!(
            boards
                .say(&s1, &talk_id, &chat, Source::Agent, line("Two"))
                .unwrap_err()
                .code,
            Code::NoSuchItem
        );
        talk(&mut boards);
        assert_eq!(
            boards
                .say(&s1, &talk_id, &chat, Source::Agent, line("Two"))
                .unwrap(),
            2
        );
        assert_eq!(boards.find(&s1, &talk_id).unwrap().revision, 3);
        let removed = boards.remove(&s1, &talk_id).unwrap();
        assert!(removed.removed);
        talk(&mut boards);
        assert_eq!(entries(&boards), [], "a board made anew starts with none");
        assert_eq!(
            boards
                .say(&s1, &talk_id, &chat, Source::Agent, line("Again"))
                .unwrap(),
            1
        );
    }

    #[test]
    fn a_line_is_checked_for_its_own_shape_then_its_board_then_its_feed() {
        let mut boards = Boards::default();
        talk(&mut boards);
        let (s1, talk_id, chat) = (id("s1"), id("talk"), id("chat"));
        let code = |boards: &mut Boards, board: &str, item: &str, spans: Vec<Span>| {
            boards
                .say(&s1, &id(board), &id(item), Source::Agent, spans)
                .unwrap_err()
                .code
        };
        assert_eq!(
            code(&mut boards, "gone", "chat", Vec::new()),
            Code::BadContent
        );
        assert_eq!(
            code(&mut boards, "talk", "chat", line("  \n ")),
            Code::BadContent
        );
        let mut linked = Span::plain("open");
        linked.link = Some("open".into());
        assert_eq!(
            code(&mut boards, "gone", "chat", vec![linked]),
            Code::BadContent
        );
        assert_eq!(
            code(
                &mut boards,
                "talk",
                "chat",
                line(&"x".repeat(symbios_canvas_protocol::MAX_SAY_BYTES + 1))
            ),
            Code::TooLarge
        );
        assert_eq!(
            code(&mut boards, "gone", "chat", line("hi")),
            Code::NoSuchBoard
        );
        assert_eq!(
            code(&mut boards, "talk", "nothing", line("hi")),
            Code::NoSuchItem
        );
        let failure = boards
            .say(&s1, &talk_id, &id("intro"), Source::Agent, line("hi"))
            .unwrap_err();
        assert_eq!(failure.code, Code::BadRequest);
        assert_eq!(
            failure.message,
            "item `intro` of board `talk` is a text, not a feed"
        );
        assert_eq!(
            boards
                .say(&id("s2"), &talk_id, &chat, Source::Agent, line("hi"))
                .unwrap_err()
                .code,
            Code::NoSuchBoard,
            "another session's board is none of this one's"
        );
        assert_eq!(entries(&boards), [], "no refused line is kept");
    }

    #[test]
    fn a_boards_entries_keep_to_their_bytes_over_all_its_feeds_the_oldest_going_and_a_line_not_kept_changes_nothing()
     {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("boards-feeds-bytes");
        let path = dir.join("boards");
        let (s1, talk_id, chat, side) = (id("s1"), id("talk"), id("chat"), id("side"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        boards
            .apply(
                &s1,
                &talk_id,
                document("Talk", vec![feed("chat", true), feed("side", false)], None),
                false,
            )
            .unwrap();
        let long = |at: u64| {
            line(&format!(
                "{at} {}",
                "w".repeat(symbios_canvas_protocol::MAX_SAY_BYTES - 8)
            ))
        };
        let feeds = |boards: &Boards| boards.find(&s1, &talk_id).unwrap().feeds.clone();
        let total = |feeds: &Feeds| feeds.values().map(crate::feeds::Feed::bytes).sum::<usize>();
        // The side feed first, then the chat, which passes the board's bytes: the side's oldest go first.
        for at in 1..=40 {
            boards
                .say(&s1, &talk_id, &side, Source::Agent, long(at))
                .unwrap();
        }
        let mut said = 0;
        while feeds(&boards)[&side]
            .entries
            .first()
            .map(|entry| entry.entry)
            == Some(1)
        {
            said += 1;
            boards
                .say(&s1, &talk_id, &chat, Source::Agent, long(said))
                .unwrap();
            assert!(said < 200, "the side's oldest went");
        }
        let now = feeds(&boards);
        assert!(total(&now) <= MAX_FEEDS_BYTES, "{}", total(&now));
        assert!(total(&now) > MAX_FEEDS_BYTES - 2 * symbios_canvas_protocol::MAX_SAY_BYTES - 1_000);
        assert_eq!(
            now[&chat].entries.len() as u64,
            said,
            "the chat's lines, the newest, all stay"
        );
        assert_eq!(
            now[&side].entries[0].entry, 2,
            "the board's oldest went, from the side"
        );
        for feed in now.values() {
            let counted: usize = feed.entries.iter().map(crate::feeds::entry_bytes).sum();
            assert_eq!(
                feed.bytes(),
                counted,
                "the count in memory is the entries' JSON"
            );
        }
        // On until the side has none: its numbers are kept, and then the chat's own oldest go.
        while !feeds(&boards)[&side].entries.is_empty() {
            said += 1;
            boards
                .say(&s1, &talk_id, &chat, Source::Agent, long(said))
                .unwrap();
        }
        said += 1;
        boards
            .say(&s1, &talk_id, &chat, Source::Agent, long(said))
            .unwrap();
        let now = feeds(&boards);
        assert_eq!(
            now[&side].next, 41,
            "a feed left with no entries keeps its numbering"
        );
        assert!(now[&chat].entries[0].entry > 1, "the chat's oldest went");
        assert_eq!(now[&chat].entries.last().unwrap().entry, said);
        assert!(total(&now) <= MAX_FEEDS_BYTES);

        // A line the disk cannot keep changes nothing: not its own entry, nor those the cap would have let go.
        let board_dir = path.join("s1").join("talk");
        fs::set_permissions(&board_dir, fs::Permissions::from_mode(0o500)).unwrap();
        let refused = boards.say(&s1, &talk_id, &chat, Source::Agent, long(said + 1));
        fs::set_permissions(&board_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(refused.unwrap_err().code, Code::Io);
        assert_eq!(feeds(&boards), now, "as they were, the count of bytes too");
        assert_eq!(
            boards
                .say(&s1, &talk_id, &side, Source::Agent, line("Back."))
                .unwrap(),
            41,
            "no number was taken"
        );
        let kept = feeds(&boards);
        drop(boards);
        let boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert_eq!(
            feeds(&boards),
            kept,
            "read back as kept, the bytes counted again"
        );
    }

    /// A document `Song` that declares `state` and `clocks`.
    fn clocked(state: State, clocks: serde_json::Value) -> Document {
        Document {
            clocks: serde_json::from_value(clocks).unwrap(),
            ..stated("Song", state)
        }
    }

    fn position(boards: &Boards, clock: &str, now: Instant) -> ClockNow {
        boards
            .clock_now(&id("s1"), &id("song"), &id(clock), now)
            .unwrap()
    }

    #[test]
    fn state_get_answers_every_clock_and_the_request_clock_plays_pauses_and_seeks_one() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                clocked(State::new(), json!({"song": {"tempo": 90}, "free": {}})),
                false,
            )
            .unwrap();
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        let read = boards.state(&s1, &song, &[]).unwrap();
        let played = boards
            .move_clock(&s1, &song, &id("song"), None, Some(Transport::Play), start)
            .unwrap();
        let sought = boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                Some(8.0),
                Some(Transport::Toggle),
                at(2.0),
            )
            .unwrap();
        let neither = boards
            .move_clock(&s1, &song, &id("song"), None, None, at(2.0))
            .unwrap_err();
        let far = boards
            .move_clock(&s1, &song, &id("song"), Some(1e7), None, at(2.0))
            .unwrap_err();
        let ghost = boards
            .move_clock(
                &s1,
                &song,
                &id("ghost"),
                None,
                Some(Transport::Play),
                at(2.0),
            )
            .unwrap_err();
        let elsewhere = boards
            .move_clock(
                &id("s2"),
                &song,
                &id("song"),
                None,
                Some(Transport::Play),
                at(2.0),
            )
            .unwrap_err();

        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!({"board": "song", "state": {}, "clocks": {
                "free": {"playing": false, "position": 0, "tempo": 60},
                "song": {"playing": false, "position": 0, "tempo": 90}
            }})
        );
        assert_eq!(
            serde_json::to_value(&played).unwrap(),
            json!({"board": "song", "clock": "song", "playing": true, "position": 0, "tempo": 90})
        );
        // Sought first, then flipped to paused, where it stays.
        assert_eq!((sought.now.playing, sought.now.position), (false, 8.0));
        assert_eq!(position(&boards, "song", at(60.0)).position, 8.0);
        assert_eq!(neither.code, Code::BadRequest);
        assert_eq!(far.code, Code::BadRequest);
        assert_eq!(ghost.code, Code::NoSuchClock);
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        assert_eq!(boards.state(&s1, &song, &[]).unwrap().clocks.len(), 2);
        assert!(!boards.runs_a_clock(&s1, &song));
    }

    #[test]
    fn a_tempo_bound_to_the_state_follows_each_change_of_it_and_holds_without_a_value_in_range() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                clocked(
                    state_of([("bpm", number(120.0))]),
                    json!({"song": {"tempo": {"value": "bpm"}}}),
                ),
                false,
            )
            .unwrap();
        let start = Instant::now();
        boards
            .move_clock(&s1, &song, &id("song"), None, Some(Transport::Play), start)
            .unwrap();
        assert!(boards.runs_a_clock(&s1, &song));
        assert_eq!(position(&boards, "song", start).tempo, Some(120.0));

        boards
            .set_state(&s1, &song, &state_of([("bpm", number(5000.0))]))
            .unwrap();
        let held = position(&boards, "song", Instant::now());
        assert_eq!(held.tempo, None);
        assert!(held.playing);
        assert!(!boards.runs_a_clock(&s1, &song));
        boards
            .operate(
                Source::Person,
                &s1,
                &song,
                &state_of([("bpm", number(60.0))]),
            )
            .unwrap();
        assert_eq!(position(&boards, "song", Instant::now()).tempo, Some(60.0));
        assert!(boards.runs_a_clock(&s1, &song));
    }

    #[test]
    fn an_apply_keeps_where_a_declared_clock_stands_and_drops_one_it_no_longer_declares() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        let two = json!({"song": {"loop": [0, 100]}, "other": {}});
        boards
            .apply(&s1, &song, clocked(State::new(), two.clone()), false)
            .unwrap();
        boards
            .move_clock(&s1, &song, &id("song"), Some(12.5), None, Instant::now())
            .unwrap();
        boards
            .move_clock(
                &s1,
                &song,
                &id("other"),
                Some(3.0),
                Some(Transport::Play),
                Instant::now(),
            )
            .unwrap();

        // The same clocks with another loop, and a title changed: a new revision.
        let changed = json!({"song": {"loop": [0, 10]}});
        let applied = boards
            .apply(
                &s1,
                &song,
                Document {
                    title: "Song, v2".into(),
                    ..clocked(State::new(), changed)
                },
                false,
            )
            .unwrap();
        let found = boards.find(&s1, &song).unwrap();
        assert!(applied.changed);
        // Kept where it stood, which the new loop wraps: 12.5 is 2.5 in a loop from 0 to 10.
        assert_eq!(position(&boards, "song", Instant::now()).position, 2.5);
        assert!(!found.runs.contains_key(&id("other")));
        assert_eq!(found.clocks_now(Instant::now()).len(), 1);
        assert!(found.clocks_unsaved);
        // Declared again, it starts at 0, paused.
        boards
            .apply(&s1, &song, clocked(State::new(), two), false)
            .unwrap();
        let other = position(&boards, "other", Instant::now());
        assert_eq!((other.playing, other.position), (false, 0.0));
        assert_eq!(position(&boards, "song", Instant::now()).position, 2.5);
    }

    #[test]
    fn where_a_clock_stands_is_kept_on_pause_and_seek_never_while_it_runs_and_it_stands_still_after_a_restart()
     {
        let dir = TestDir::new("boards-clocks");
        let path = dir.join("boards");
        let (s1, song) = (id("s1"), id("song"));
        let open = || Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let file = path.join("s1").join("song").join("clocks.json");
        let mut boards = open();
        boards
            .apply(
                &s1,
                &song,
                clocked(State::new(), json!({"song": {"tempo": 600}})),
                false,
            )
            .unwrap();
        let start = Instant::now();

        boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                Some(4.0),
                Some(Transport::Play),
                start,
            )
            .unwrap();
        assert!(boards.has_unsaved());
        boards.save_values(start);
        let sought: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            sought,
            json!({"format": 1, "session": "s1", "board": "song", "clocks": {"song": 4.0}})
        );
        // While it only runs, nothing waits to be written, and nothing is.
        fs::remove_file(&file).unwrap();
        assert!(!boards.has_unsaved());
        boards.save_values(start + Duration::from_secs(5));
        assert!(!file.exists());
        // A pause is kept.
        let paused_at = start + Duration::from_secs(1);
        boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                None,
                Some(Transport::Pause),
                paused_at,
            )
            .unwrap();
        boards.save_values(paused_at + WRITE_EVERY);
        let paused: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(paused["clocks"]["song"], json!(14.0));
        // Played again, and the canvas ends while it plays: where it stands is kept, and it comes back paused there.
        boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                None,
                Some(Transport::Play),
                Instant::now(),
            )
            .unwrap();
        boards.stop_clocks();
        boards.save_at_exit();
        let ended = position(&boards, "song", Instant::now()).position;
        drop(boards);
        let back = open();
        let stands = position(&back, "song", Instant::now() + Duration::from_secs(10));
        assert!(!stands.playing);
        assert!(
            stands.position >= 14.0 && stands.position <= ended,
            "{} {ended}",
            stands.position
        );
        drop(back);
        // A file that does not read is set aside, and the clock stands at 0.
        fs::write(&file, b"{\"clocks\": ").unwrap();
        let unread = open();
        assert_eq!(position(&unread, "song", Instant::now()).position, 0.0);
        assert!(!file.exists());
    }

    #[test]
    fn a_change_that_names_a_clock_the_board_lacks_or_takes_away_what_a_clock_reads_is_refused() {
        let mut boards = Boards::default();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                clocked(
                    state_of([("bpm", number(90.0)), ("to", number(0.0))]),
                    json!({"song": {"tempo": {"value": "bpm"}, "cues": [
                        {"at": 0, "do": [{"clock": "song", "seek": {"value": "to"}}]}
                    ]}}),
                ),
                false,
            )
            .unwrap();
        let ghost = put_control("go", json!({"kind": "transport", "clock": "ghost"}));
        let real = put_control("go", json!({"kind": "transport", "clock": "song"}));
        let shown = Change::Layout(Some(layout(
            json!({"column": [{"item": "go", "live": {"shown": {"playing": "ghost"}}}]}),
        )));
        let (bpm_gone, _) = declare([("bpm", None)]);
        let (to_gone, _) = declare([("to", None)]);

        let refused = boards
            .patch(&s1, &song, &[ghost.0], vec![ghost.1])
            .unwrap_err();
        let tempo_gone = boards
            .patch(&s1, &song, &[bpm_gone], vec![Ok(None)])
            .unwrap_err();
        let seek_gone = boards
            .patch(&s1, &song, &[to_gone], vec![Ok(None)])
            .unwrap_err();
        let put = boards.patch(&s1, &song, &[real.0], vec![real.1]).unwrap();
        let laid = boards
            .patch(&s1, &song, &[shown], vec![Ok(None)])
            .unwrap_err();

        assert_eq!(refused.problems[0].code, Code::NoSuchClock);
        assert!(refused.problems[0].message.contains("the clock `ghost`"));
        assert!(
            tempo_gone.problems[0]
                .message
                .contains("the tempo of the clock `song`")
        );
        assert!(
            seek_gone.problems[0]
                .message
                .contains("clocks.song.cues[0].do")
        );
        assert!(put.changed);
        assert_eq!(laid.problems[0].code, Code::NoSuchClock);
    }

    #[test]
    fn a_sound_item_is_not_taken_away_nor_put_as_another_kind_while_anything_names_it() {
        let dir = TestDir::new("boards-sound-named");
        let store = crate::store::Store::open(&dir.join("store"), 1 << 20).unwrap();
        let keep = |wire: serde_json::Value| -> HeldItem {
            let item: Item = serde_json::from_value(wire).unwrap();
            crate::items::keep(&store, &item).unwrap()
        };
        let chime =
            keep(json!({"id": "chime", "content": {"kind": "sound", "tone": {"shape": "click"}}}));
        let ring = keep(
            json!({"id": "ring", "content": {"kind": "button", "label": "Ring"},
                               "do": [{"sound": "chime", "transport": "play"}]}),
        );
        let words = keep(json!({"id": "chime", "content": {"kind": "text", "text": "no sound"}}));
        let (s1, song) = (id("s1"), id("song"));
        let rung = || Document {
            items: vec![chime.clone(), ring.clone()],
            ..document("Song", Vec::new(), None)
        };
        let as_words = || {
            Change::Put(
                serde_json::from_value(json!({"id": "chime",
            "content": {"kind": "text", "text": "no sound"}}))
                .unwrap(),
            )
        };
        let mut boards = Boards::default();
        boards.apply(&s1, &song, rung(), false).unwrap();

        // While the button's `do` names it: a patch's remove, a patch's put of another kind, an `item_remove` and an
        // `item_put` of another kind are refused at that change, and say what names it.
        let removed = boards
            .patch(&s1, &song, &[Change::Remove(id("chime"))], vec![Ok(None)])
            .unwrap_err();
        let replaced = boards
            .patch(&s1, &song, &[as_words()], vec![Ok(Some(words.clone()))])
            .unwrap_err();
        let item_removed = boards.remove_item(&s1, &song, &id("chime")).unwrap_err();
        let item_put = boards.put_item(&s1, &song, words.clone()).unwrap_err();
        assert_eq!(places(&removed), [("changes[0]", Code::BadDocument)]);
        assert_eq!(places(&replaced), [("changes[0]", Code::BadDocument)]);
        for (failure, says) in [
            (
                &removed.problems[0].message,
                "the change removes the sound item `chime`",
            ),
            (
                &replaced.problems[0].message,
                "the change puts a text as `chime`",
            ),
            (
                &item_removed.message,
                "the change removes the sound item `chime`",
            ),
            (&item_put.message, "the change puts a text as `chime`"),
        ] {
            assert!(failure.contains(says), "{failure}");
            assert!(
                failure.contains("the item `ring`, at do[0].sound, names it"),
                "{failure}"
            );
        }
        assert_eq!(item_removed.code, Code::BadDocument);
        assert_eq!(item_put.code, Code::BadDocument);
        assert_eq!(
            boards.find(&s1, &song).unwrap().revision,
            1,
            "nothing changed"
        );

        // Once nothing names it, each is allowed.
        let patched = boards
            .patch(
                &s1,
                &song,
                &[Change::Remove(id("ring")), Change::Remove(id("chime"))],
                vec![Ok(None), Ok(None)],
            )
            .unwrap();
        assert!(patched.changed);
        boards.apply(&s1, &song, rung(), false).unwrap();
        boards
            .patch(
                &s1,
                &song,
                &[Change::Remove(id("ring")), as_words()],
                vec![Ok(None), Ok(Some(words.clone()))],
            )
            .unwrap();
        boards.apply(&s1, &song, rung(), false).unwrap();
        boards.remove_item(&s1, &song, &id("ring")).unwrap();
        assert!(
            boards
                .remove_item(&s1, &song, &id("chime"))
                .unwrap()
                .removed
        );
        boards.apply(&s1, &song, rung(), false).unwrap();
        boards.remove_item(&s1, &song, &id("ring")).unwrap();
        assert!(boards.put_item(&s1, &song, words.clone()).unwrap().replaced);

        // A key's, a `when`'s or a cue's actions, a live `sounding` of another item, and a node's `shown`, name it too.
        let shown = keep(
            json!({"id": "lamp", "content": {"kind": "text", "text": "on"},
                                "live": {"shown": {"sounding": "chime"}}}),
        );
        let plain = keep(json!({"id": "lamp", "content": {"kind": "text", "text": "on"}}));
        let play = json!([{"sound": "chime", "transport": "play"}]);
        let with = |what: &str| -> Document {
            let mut document = Document {
                items: vec![chime.clone(), plain.clone()],
                state: State::from([(id("on"), StateValue::Bool(false))]),
                ..document("Song", Vec::new(), None)
            };
            match what {
                "key" => document.keys = serde_json::from_value(json!({"Space": play})).unwrap(),
                "when" => {
                    document.when =
                        serde_json::from_value(json!([{"changes": "on", "do": play}])).unwrap();
                }
                "cue" => {
                    document.clocks =
                        serde_json::from_value(json!({"song": {"cues": [{"at": 1, "do": play}]}}))
                            .unwrap();
                }
                "live" => document.items[1] = shown.clone(),
                "layout" => {
                    document.layout = Some(layout(json!({"column": [{"item": "chime"},
                        {"item": "lamp", "live": {"shown": {"sounding": "chime"}}}]})));
                }
                _ => {}
            }
            document
        };
        for (what, says) in [
            ("key", "the key `Space`, at keys.Space[0].sound, names it"),
            ("when", "the `when` at when[0].do[0].sound names it"),
            ("cue", "the cue at clocks.song.cues[0].do[0].sound names it"),
            ("live", "the item `lamp`, at live.shown, names it"),
            (
                "layout",
                "the live `shown` of the node at layout.column[1] names it",
            ),
        ] {
            boards.apply(&s1, &song, with(what), false).unwrap();
            let refused = boards.remove_item(&s1, &song, &id("chime")).unwrap_err();
            assert_eq!(refused.code, Code::BadDocument, "{what}");
            assert!(
                refused.message.contains(says),
                "{what}: {}",
                refused.message
            );
            boards.apply(&s1, &song, with("nothing"), false).unwrap();
            assert!(
                boards
                    .remove_item(&s1, &song, &id("chime"))
                    .unwrap()
                    .removed,
                "{what}"
            );
        }
        // A node that holds the sound item alone goes with it, and its `shown` names it no more.
        boards
            .apply(
                &s1,
                &song,
                Document {
                    items: vec![chime.clone()],
                    layout: Some(layout(json!({"column": [
                        {"item": "chime", "live": {"shown": {"sounding": "chime"}}}
                    ]}))),
                    ..document("Song", Vec::new(), None)
                },
                false,
            )
            .unwrap();
        assert!(
            boards
                .remove_item(&s1, &song, &id("chime"))
                .unwrap()
                .removed
        );
    }

    #[test]
    fn a_pin_and_an_archive_are_kept_on_disk_and_read_again_and_a_board_brought_back_is_in_use() {
        let dir = TestDir::new("boards-shelf");
        let path = dir.join("boards");
        let (s1, plan, talk) = (id("s1"), id("plan"), id("talk"));
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            boards
                .apply(
                    &s1,
                    &plan,
                    document("Plan", vec![held("intro", "a")], None),
                    false,
                )
                .unwrap();
            boards
                .apply(
                    &s1,
                    &talk,
                    document("Talk", vec![held("intro", "b")], None),
                    false,
                )
                .unwrap();

            assert!(boards.pin(&s1, &plan, true).unwrap());
            assert!(!boards.pin(&s1, &plan, true).unwrap(), "pinned already");
            assert!(boards.archive(&s1, &talk, true).unwrap());
            assert!(
                !boards.archive(&s1, &talk, true).unwrap(),
                "archived already"
            );
            assert_eq!(
                boards.pin(&s1, &id("gone"), true).unwrap_err().code,
                Code::NoSuchBoard
            );
            let listed: Vec<(String, bool, bool)> = boards
                .list(None)
                .boards
                .into_iter()
                .map(|board| (board.board.to_string(), board.pinned, board.archived))
                .collect();
            assert_eq!(
                listed,
                [
                    ("plan".to_owned(), true, false),
                    ("talk".to_owned(), false, true)
                ]
            );
        }
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        // Sound allowed on every board, but for one archived, which no one sees.
        boards.use_sounds(Sounds::new(
            Box::new(crate::sound::Silent::default()),
            symbios_canvas_protocol::SoundSettings::Allowed,
        ));
        let shelf = |boards: &Boards, board: &Id| boards.find(&s1, board).unwrap().shelf;
        assert!(shelf(&boards, &plan).pinned && !shelf(&boards, &plan).archived);
        assert!(shelf(&boards, &talk).archived && !shelf(&boards, &talk).pinned);
        assert!(boards.sounds.allowed(&s1, &plan) && !boards.sounds.allowed(&s1, &talk));
        let before = SystemTime::now();
        assert!(boards.archive(&s1, &talk, false).unwrap());
        assert!(
            boards.find(&s1, &talk).unwrap().used >= before,
            "brought back, it is in use"
        );
        assert!(boards.sounds.allowed(&s1, &talk), "and may sound again");
        assert!(boards.archive(&s1, &plan, true).unwrap());
        assert!(!boards.sounds.allowed(&s1, &plan), "archived, it is hushed");
        assert!(boards.archive(&s1, &plan, false).unwrap());
        drop(boards);
        let boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        assert!(!shelf(&boards, &talk).archived);
        assert!(shelf(&boards, &plan).pinned);
    }

    #[test]
    fn a_shelf_that_does_not_read_is_set_aside_and_one_of_a_newer_format_holds_its_board_back() {
        let dir = TestDir::new("boards-shelf-unread");
        let path = dir.join("boards");
        let (s1, plan, talk) = (id("s1"), id("plan"), id("talk"));
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            for board in [&plan, &talk] {
                boards
                    .apply(
                        &s1,
                        board,
                        document("A board", vec![held("intro", "a")], None),
                        false,
                    )
                    .unwrap();
                boards.pin(&s1, board, true).unwrap();
            }
        }
        fs::write(
            path.join("s1").join("plan").join("shelf.json"),
            b"{\"format\": 1, \"pin",
        )
        .unwrap();
        fs::write(
            path.join("s1").join("talk").join("shelf.json"),
            format!(
                r#"{{"format": {}, "session": "s1", "board": "talk"}}"#,
                FORMAT + 1
            ),
        )
        .unwrap();

        let boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();

        let found = boards.find(&s1, &plan).expect("the board loads");
        assert_eq!((found.shelf.pinned, found.shelf.archived), (false, false));
        let aside: Vec<String> = fs::read_dir(path.join("s1").join("plan"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".unread-shelf-"))
            .collect();
        assert_eq!(aside.len(), 1, "what was there is kept");
        assert!(boards.find(&s1, &talk).is_none(), "a newer build put it");
    }

    #[test]
    fn a_board_left_unused_past_the_time_set_is_archived_unless_pinned_or_in_front_and_its_use_survives_a_restart()
     {
        let dir = TestDir::new("boards-unused");
        let path = dir.join("boards");
        let (s1, plan, talk, pinned) = (id("s1"), id("plan"), id("talk"), id("pinned"));
        let day = Duration::from_secs(24 * 60 * 60);
        let later = SystemTime::now() + 2 * day;
        {
            let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
            for board in [&plan, &talk, &pinned] {
                boards
                    .apply(
                        &s1,
                        board,
                        document("A board", vec![held("intro", "a")], None),
                        false,
                    )
                    .unwrap();
            }
            boards.pin(&s1, &pinned, true).unwrap();

            // Never, the default, archives nothing, and keeps when the board in front was last in use.
            assert!(
                boards
                    .archive_unused(None, Some((&s1, &talk)), later)
                    .is_empty()
            );
        }
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();

        let archived = boards.archive_unused(Some(day), None, later + day / 2);

        assert_eq!(archived, [(s1.clone(), plan.clone())]);
        assert!(boards.find(&s1, &plan).unwrap().shelf.archived);
        assert!(
            !boards.find(&s1, &talk).unwrap().shelf.archived,
            "in use half a day ago"
        );
        assert!(!boards.find(&s1, &pinned).unwrap().shelf.archived, "pinned");
        assert!(
            boards
                .archive_unused(Some(day), None, later + day / 2)
                .is_empty(),
            "archived once"
        );
    }

    #[test]
    fn a_board_restored_to_a_past_revision_takes_it_as_its_next_revision_and_its_history_is_what_its_agent_authored()
     {
        let dir = TestDir::new("boards-restore");
        let path = dir.join("boards");
        let (s1, plan) = (id("s1"), id("plan"));
        let mut boards = Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        for text in ["one", "two", "three"] {
            boards
                .apply(
                    &s1,
                    &plan,
                    document("Plan", vec![held("intro", text)], None),
                    false,
                )
                .unwrap();
        }
        boards
            .apply_marked(
                &s1,
                &plan,
                document("Plan", vec![held("intro", "a refresh")], None),
                false,
                true,
            )
            .unwrap();
        boards
            .apply(
                &s1,
                &plan,
                document("Plan", vec![held("intro", "five")], None),
                false,
            )
            .unwrap();
        assert_eq!(boards.history(&s1, &plan), [1, 2, 3, 5]);
        assert_eq!(
            boards.at_revision(&s1, &plan, 2).unwrap().items,
            [held("intro", "two")]
        );

        let restored = boards.restore(&s1, &plan, 2).unwrap();

        assert_eq!((restored.revision, restored.changed), (6, true));
        let found = boards.find(&s1, &plan).unwrap();
        assert_eq!(found.items, [held("intro", "two")]);
        assert_eq!(boards.history(&s1, &plan), [1, 2, 3, 5, 6]);
        let again = boards.restore(&s1, &plan, 6).unwrap();
        assert_eq!(
            (again.revision, again.changed),
            (6, false),
            "the latest changes nothing"
        );
        fs::remove_file(path.join("s1").join("plan").join("1.json")).unwrap();
        assert_eq!(
            boards.restore(&s1, &plan, 1).unwrap_err().code,
            Code::NoSuchRevision
        );
        // A board kept in memory only has its latest alone.
        let mut memory = Boards::default();
        for text in ["one", "two"] {
            memory
                .apply(
                    &s1,
                    &plan,
                    document("Plan", vec![held("intro", text)], None),
                    false,
                )
                .unwrap();
        }
        assert_eq!(memory.history(&s1, &plan), [2]);
        assert_eq!(
            memory.restore(&s1, &plan, 1).unwrap_err().code,
            Code::NoSuchRevision
        );
    }
}
