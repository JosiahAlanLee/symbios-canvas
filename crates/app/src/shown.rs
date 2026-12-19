//! What the window shows of a board's items: their contents, read from the store and made ready to draw by threads
//! of their own ([`Loader`]), so that reading a file, parsing a document or decoding an image never holds up a frame,
//! and kept ready while there is room ([`Shown`]).
//!
//! A content is asked for the first time a board in front shows it. Its item says "loading" until a loader has it
//! ready and wakes the loop; nothing polls in between, so a canvas that waits for a content draws nothing meanwhile.
//! An image takes its place on the board before it is ready, as its item gives its size, and is asked for, and kept
//! as drawn, only while that place is in sight: a long board of images holds those on screen, and as many of the
//! rest as there is room for ([`KEPT_BYTES`]).
//!
//! What an item shows is capped, as a content may be large: the first [`SHOWN_CHARS`] characters of a text or a
//! document, and a table's first rows, up to [`SHOWN_CELLS`] cells of at most [`SHOWN_CELL_CHARS`] characters each.
//! The caps apply as a content is made ready, so that no frame lays out more than they allow. The store keeps the
//! whole content, and the item says how much more there is.
//!
//! A styled text shows its first [`SHOWN_CHARS`] characters too, and a code view every line, each cut at
//! [`styled::SHOWN_LINE_CHARS`] characters, its numbers worked out as it is made ready; only the rows of a code view
//! in sight are laid out ([`styled`]). The pointer over a line of a code view that a mark's words go after shows them
//! whole.
//!
//! A drawing (canvas #48) is made ready once, its groups applied and its curves cut, and scaled to its place and
//! painted in each pass ([`draw`]). It takes its place before it is ready, as an image does, from the view and the size
//! its item gives, and is asked for only while that place is in sight. The pointer over one of its shapes with a tip
//! shows the tip, and a click on it tells the spot in the drawing's units and the shape it fell on ([`Placed`]).
//!
//! A control has no content to make ready: it is drawn at once, with the board's values ([`Controls`]).
//!
//! An item's live properties (canvas #42) are evaluated as it is drawn, with the values of the pass: an item or a
//! layout's node whose `shown` gives false, or no value, draws nothing and takes no room, a live title or caption is
//! drawn as the item's own would be, and a live `text` or `markdown` is drawn in place of the item's content, which is
//! then not asked for. A node's `shown` is worked out once a pass, and every part of the pass that lays the node out
//! takes that one answer ([`Laying::shows`]). Each item keeps the live document it gave last, parsed, which it parses
//! again only as its text changes, while it is drawn ([`LIVE_KEPT_FRAMES`]).
//!
//! An item's clip edges (canvas #24), live or moved by a track, cut all it draws, its title and caption with it, at
//! fractions of its box, and nothing it draws outside them takes the pointer, so that a click there reaches what lies
//! under it: an image over another in layers, its left edge following a value, wipes from the one to the other
//! ([`Shown::draw_clipped`]). An item that gives no edge is drawn as it always was.
//!
//! An item the agent marks (canvas #18), by its `mark` or while its live `mark` gives true, is drawn with a frame round
//! what it draws, a button's own rect rather than its share of a row (canvas #59, [`draw_frame`]), and an image's
//! `marks` over it, as it is scaled, once its picture is there ([`draw_marks`]). Neither moves anything, and both are
//! drawn with the rest of the pass, in no frame of their own. A mark's words are drawn on one line beside it, cut
//! short, and only those of an image in sight are laid out ([`draw_words`]); the pointer over a mark shows them whole.
//!
//! A board's tracks (canvas #50) are read through the page's controls, at their clocks' positions: an item's or a
//! node's `shown`, a pages node's `page`, an item's live properties, and a drawing's shapes, which are made ready for
//! the tracks that move them, once, and moved in each pass ([`Motion`]). Its transitions are drawn on the window's
//! page by the time of the pass ([`eased`]): a pages node's page slides, the new page in from the right as the old
//! leaves to the left on a turn to a higher page, the other way to a lower one; and an item or a node fades in as it
//! is shown, taking its room at once, and out as it is hidden, keeping its room until it has faded. What leaves is
//! drawn with controls that take nothing, under a cover that takes the pointer ([`Shown::draw_leaving`]). While one
//! is under way the page asks egui for the next frame. A snapshot's and the stand-in's pages draw each as it ends.
//!
//! A board's notes (canvas #19) show on their items the same way, in nothing's room: a note at a pixel of an image is
//! a numbered pin over its picture, over its marks ([`draw_pins`]), a note at a point of a scene a pin over its view
//! where the point shows, unless something stands in front of it (canvas #23, [`draw_scene_pins`]), and an item's
//! other notes are a badge with their count beside the top right of what it draws, or over that corner where its place
//! leaves no room ([`badge_of`]). The pointer over one shows its notes' words, and in the window a click on one opens
//! the panel of notes there ([`Shown::draw_placed`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bevy::log::warn;
use bevy::prelude::Resource;
use bevy_egui::egui;
use symbios_canvas_protocol::scene::Pose;
use symbios_canvas_protocol::track::{Ease, Transition};
use symbios_canvas_protocol::{
    CameraAt, Cell, Cut, HeldContent, HeldItem, Id, Mark, Node, Part, StoredTable, read_code,
    read_draw, read_styled,
};

use crate::control::Waker;
use crate::controls::{Clip, Controls, Guard, Surface};
use crate::draw::{self, Motion, Placed, ShownDrawing};
use crate::feeds;
use crate::items;
use crate::markdown::{self, Block};
use crate::notes::{Note, Spot};
use crate::picks::{Picking, View};
use crate::store::Store;
use crate::styled::{self, ShownCode, ShownStyled};
use crate::views::{self, Showing, ViewKey};

/// The longest side of an image as the window keeps it ready, in pixels: one scaled down to it still fills a large
/// board, and the store keeps the file whole.
pub const DISPLAY_SIDE: u32 = 2048;

/// How many characters of a text or of a Markdown document an item shows.
const SHOWN_CHARS: usize = 100_000;

/// How many blocks of a Markdown document an item shows.
const SHOWN_BLOCKS: usize = 2_000;

/// How many cells of a table an item shows, its columns' names among them.
const SHOWN_CELLS: usize = 2_000;

/// How many rows of a table an item shows at most, however few its columns.
const SHOWN_ROWS: usize = 500;

/// How many characters of a cell, or of a column's name, a table shows.
const SHOWN_CELL_CHARS: usize = 200;

/// How many characters of an item's title, of its caption, and of an image's words an item shows.
pub(crate) const SHOWN_LABEL_CHARS: usize = 500;

/// How many bytes of contents the window keeps ready besides those of the board in front, which it always keeps.
const KEPT_BYTES: usize = 512 * 1024 * 1024;

/// How many threads make contents ready: one can decode a large image while another reads the rest.
const LOADERS: usize = 2;

/// How long a content that could not be made ready waits before its board, drawn again, asks for it again: a put of
/// the same content mends a copy the disk spoiled.
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// A content made ready to draw, as a loader hands it over.
pub enum Ready {
    /// A text's first characters, and how many bytes follow them.
    Text {
        shown: String,
        more: usize,
    },
    /// The blocks of a document's first characters, and how many bytes follow them.
    Markdown {
        blocks: Vec<Block>,
        more: usize,
    },
    Image(egui::ColorImage),
    Table(ShownTable),
    Styled(ShownStyled),
    Code(ShownCode),
    Draw(ShownDrawing),
}

/// A table as an item shows it: its columns' names and its first rows, each cell as its text, cut when long.
pub struct ShownTable {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    /// How many rows follow those shown.
    more: usize,
}

/// How many of its first rows an item shows of a table of `columns` columns: as many as [`SHOWN_CELLS`] and
/// [`SHOWN_ROWS`] allow, and always one.
fn rows_shown(columns: usize) -> usize {
    let width = columns.max(1);
    (SHOWN_CELLS.saturating_sub(width) / width).clamp(1, SHOWN_ROWS)
}

/// A count as an answer says it.
fn said(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// What an item leaves out of a text of which `more` bytes follow the characters it shows (canvas #82); nothing when
/// none do.
fn text_cut(more: usize) -> Cut {
    Cut {
        chars: (more > 0).then(|| said(SHOWN_CHARS)),
        more_bytes: (more > 0).then(|| said(more)),
        ..Cut::default()
    }
}

/// What an item leaves out of a document whose first characters make `blocks` blocks, and of which `more` bytes
/// follow them.
fn document_cut(blocks: usize, more: usize) -> Cut {
    Cut {
        blocks: (blocks > SHOWN_BLOCKS).then(|| [said(SHOWN_BLOCKS), said(blocks)]),
        ..text_cut(more)
    }
}

/// What an item leaves out of a table of which it shows `shown` rows, and `more` follow them.
fn table_cut(shown: u64, more: u64) -> Cut {
    Cut {
        rows: (more > 0).then(|| [shown, shown.saturating_add(more)]),
        ..Cut::default()
    }
}

/// How many bytes of `text` follow its first `most` characters.
fn bytes_past(text: &str, most: usize) -> usize {
    text.char_indices()
        .nth(most)
        .map_or(0, |(end, _)| text.len() - end)
}

/// Whether an item may leave out some of `content`, by what the board holds of it alone (canvas #82): the look that
/// costs a change nothing for the usual item, before [`cut_put`] reads what only the content says. A character takes
/// a byte at least, and a block of a document two but for the last, a character and its line's end.
pub fn may_cut(content: &HeldContent) -> bool {
    match content {
        HeldContent::Text { size, .. } | HeldContent::Styled { size, .. } => {
            *size > said(SHOWN_CHARS)
        }
        HeldContent::Markdown { size, .. } => *size > said(SHOWN_CHARS.min(SHOWN_BLOCKS * 2)),
        HeldContent::Table { columns, rows, .. } => *rows > said(rows_shown(columns.len())),
        _ => false,
    }
}

/// What an item leaves out of `content` as the board holds it, which a change's answer says of what the change put
/// (canvas #82): the same as a picture that drew it would say ([`Shown::cut_of`]). A table's rows are the board's to
/// say; a text, a document and a styled text are read from `store`, and one that does not read back says nothing
/// here, as the board says why once it draws it.
pub fn cut_put(store: &Store, content: &HeldContent) -> Cut {
    let text = |hash: &str| String::from_utf8(store.get(hash).ok()?).ok();
    match content {
        HeldContent::Table { columns, rows, .. } => {
            let shown = said(rows_shown(columns.len())).min(*rows);
            table_cut(shown, rows - shown)
        }
        HeldContent::Text { hash, .. } => text(hash).map_or_else(Cut::default, |text| {
            text_cut(bytes_past(&text, SHOWN_CHARS))
        }),
        HeldContent::Markdown { hash, .. } => text(hash).map_or_else(Cut::default, |text| {
            let (source, more) = first_chars(text, SHOWN_CHARS);
            // A block takes a line at least, so a document of few lines is not read into blocks to count them.
            let blocks = if source.lines().nth(SHOWN_BLOCKS).is_some() {
                markdown::parse(&source).len()
            } else {
                0
            };
            document_cut(blocks, more)
        }),
        HeldContent::Styled { hash, .. } => store
            .get(hash)
            .ok()
            .and_then(|bytes| read_styled(&bytes).ok())
            .map_or_else(Cut::default, |spans| {
                text_cut(ShownStyled::of(&spans, SHOWN_CHARS).more())
            }),
        _ => Cut::default(),
    }
}

impl ShownTable {
    /// As many of the table's first rows as [`rows_shown`] says.
    fn of(table: &StoredTable) -> Self {
        let shown = rows_shown(table.columns.len());
        Self {
            columns: table
                .columns
                .iter()
                .map(|name| cut(name, SHOWN_CELL_CHARS).into_owned())
                .collect(),
            rows: table
                .rows
                .iter()
                .take(shown)
                .map(|row| row.iter().map(cell_text).collect())
                .collect(),
            more: table.rows.len().saturating_sub(shown),
        }
    }

    fn bytes(&self) -> usize {
        let text = |text: &String| size_of::<String>() + text.len();
        self.columns.iter().map(text).sum::<usize>()
            + self.rows.iter().flatten().map(text).sum::<usize>()
    }

    /// What it leaves out of its table.
    fn cut(&self) -> Cut {
        table_cut(said(self.rows.len()), said(self.more))
    }
}

/// A cell as a table shows it.
fn cell_text(cell: &Cell) -> String {
    match cell {
        Cell::Empty => String::new(),
        Cell::Bool(value) => value.to_string(),
        Cell::Number(number) => number.to_string(),
        Cell::Text(text) => cut(text, SHOWN_CELL_CHARS).into_owned(),
    }
}

/// `text` cut after `most` characters, with "…" to say so.
pub fn cut(text: &str, most: usize) -> Cow<'_, str> {
    match text.char_indices().nth(most) {
        Some((end, _)) => Cow::Owned(format!("{}…", &text[..end])),
        None => Cow::Borrowed(text),
    }
}

/// What the window has of a content.
enum Entry {
    /// Asked for, and on its way.
    Loading,
    Text {
        shown: String,
        more: usize,
    },
    Markdown {
        blocks: Vec<Block>,
        more: usize,
    },
    Image(egui::TextureHandle),
    Table(ShownTable),
    Styled(ShownStyled),
    Code(ShownCode),
    /// A drawing, shared with the pass's [`Placed`], which a click and the pointer look at after it is painted.
    Draw(Arc<ShownDrawing>),
    /// It could not be made ready: why, and when that was.
    Failed {
        why: String,
        at: Instant,
    },
}

impl Entry {
    /// About how many bytes it holds.
    fn bytes(&self) -> usize {
        match self {
            Self::Loading => 0,
            Self::Text { shown, .. } => shown.len(),
            Self::Markdown { blocks, .. } => blocks.iter().map(Block::bytes).sum(),
            Self::Image(texture) => texture.size()[0] * texture.size()[1] * 4,
            Self::Table(table) => table.bytes(),
            Self::Styled(styled) => styled.bytes(),
            Self::Code(code) => code.bytes(),
            Self::Draw(drawing) => drawing.bytes(),
            Self::Failed { why, .. } => why.len(),
        }
    }

    /// What an item leaves out of the content (canvas #82): nothing of one it shows whole, of one that is not
    /// ready, and of an image and a drawing, which are scaled and never cut.
    fn cut(&self) -> Cut {
        match self {
            Self::Text { more, .. } => text_cut(*more),
            Self::Markdown { blocks, more } => document_cut(blocks.len(), *more),
            Self::Table(table) => table.cut(),
            Self::Styled(styled) => text_cut(styled.more()),
            Self::Loading
            | Self::Image(_)
            | Self::Code(_)
            | Self::Draw(_)
            | Self::Failed { .. } => Cut::default(),
        }
    }
}

/// What a content is, which says how to make it ready. One file may be two kinds, as a text and a document of the
/// same bytes share a hash, and is kept ready as each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Markdown,
    Image,
    Table,
    Styled,
    Code,
    Draw,
}

impl Kind {
    /// The hash and the kind of a content to make ready; none for a control, a feed, a sound and a scene, which show
    /// none: a sound's file is read as it plays ([`crate::sound`]), and a scene's models are loaded for its stage
    /// ([`crate::views`]).
    fn of(content: &HeldContent) -> Option<(&str, Self)> {
        Some(match content {
            HeldContent::Text { hash, .. } => (hash, Self::Text),
            HeldContent::Markdown { hash, .. } => (hash, Self::Markdown),
            HeldContent::Image { hash, .. } => (hash, Self::Image),
            HeldContent::Table { hash, .. } => (hash, Self::Table),
            HeldContent::Styled { hash, .. } => (hash, Self::Styled),
            HeldContent::Code { hash, .. } => (hash, Self::Code),
            HeldContent::Draw { hash, .. } => (hash, Self::Draw),
            HeldContent::Control(_)
            | HeldContent::Feed { .. }
            | HeldContent::Sound { .. }
            | HeldContent::Scene { .. } => {
                return None;
            }
        })
    }
}

/// A content as the window keeps it: its hash and its kind, and for a drawing that tracks move, the motion it is made
/// ready for ([`Motion`]): one drawing is kept ready for each motion it is drawn with, so a pass never makes one
/// ready again. A document applied with other tracks for a drawing gives it another motion, which it is made ready
/// for once more, and it shows as loading until it is, as a drawing whose content changed does.
type Key = (String, Kind, Option<Arc<Motion>>);

/// The loaders: threads that read contents from the store and make them ready to draw, and wake the app's loop as
/// each is ready.
#[derive(Resource)]
pub struct Loader {
    asks: mpsc::Sender<Key>,
    ready: Mutex<mpsc::Receiver<(Key, Result<Ready, String>)>>,
    /// The link of the context that draws with it to the stages of its scenes ([`crate::views`]); none for a context
    /// that draws a plain panel in a scene's place, as the stand-in's and every one of a canvas without a renderer do.
    views: Option<views::Link>,
}

impl Loader {
    /// Starts the loaders' threads, which read from `store` and wake the loop with `waker`.
    pub fn start(store: Store, waker: Waker) -> Result<Self, String> {
        let (asks, asked) = mpsc::channel::<Key>();
        let asked = Arc::new(Mutex::new(asked));
        let (done, ready) = mpsc::channel();
        for number in 0..LOADERS {
            let (asked, done, store, waker) = (
                Arc::clone(&asked),
                done.clone(),
                store.clone(),
                waker.clone(),
            );
            thread::Builder::new()
                .name(format!("canvas-loader-{number}"))
                .spawn(move || {
                    loop {
                        // The lock is held while waiting for an ask, and let go before the content is made ready.
                        let next = asked.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok((hash, kind, motion)) = next else {
                            return;
                        };
                        let made = make_ready(&store, &hash, kind, motion.as_deref());
                        if done.send(((hash, kind, motion), made)).is_err() {
                            return;
                        }
                        waker.wake();
                    }
                })
                .map_err(|error| format!("starting the loaders' threads: {error}"))?;
        }
        Ok(Self {
            asks,
            ready: Mutex::new(ready),
            views: None,
        })
    }

    /// The loaders, whose context draws each scene from its stage, through `link` ([`crate::views`]).
    pub fn with_views(self, link: views::Link) -> Self {
        Self {
            views: Some(link),
            ..self
        }
    }

    /// The link of its context to the stages of its scenes, if it has one.
    pub fn views(&self) -> Option<&views::Link> {
        self.views.as_ref()
    }

    /// Asks for a content, a drawing made ready for `motion`.
    fn ask(&self, hash: &str, kind: Kind, motion: Option<&Arc<Motion>>) {
        // INTENTIONAL: loaders that have stopped leave the item saying "loading"; the log says why.
        let _ = self.asks.send((hash.to_owned(), kind, motion.cloned()));
    }
}

/// Reads a content from the store and makes it ready to draw, within the caps of what an item shows; a drawing for
/// the tracks that move it, `motion` ([`ShownDrawing::moved_by`]).
pub fn make_ready(
    store: &Store,
    hash: &str,
    kind: Kind,
    motion: Option<&Motion>,
) -> Result<Ready, String> {
    let bytes = store
        .get(hash)
        .map_err(|error| format!("the canvas's copy could not be read: {error}"))?;
    let text = |bytes: Vec<u8>| {
        String::from_utf8(bytes).map_err(|error| format!("the canvas's copy is not UTF-8: {error}"))
    };
    Ok(match kind {
        Kind::Text => {
            let (shown, more) = first_chars(text(bytes)?, SHOWN_CHARS);
            Ready::Text { shown, more }
        }
        Kind::Markdown => {
            let (source, more) = first_chars(text(bytes)?, SHOWN_CHARS);
            Ready::Markdown {
                blocks: markdown::parse(&source),
                more,
            }
        }
        Kind::Image => {
            let (_, image) = items::decode(&bytes).map_err(|failure| failure.message)?;
            let image = if image.width().max(image.height()) > DISPLAY_SIDE {
                image.thumbnail(DISPLAY_SIDE, DISPLAY_SIDE)
            } else {
                image
            };
            let size = [image.width() as usize, image.height() as usize];
            Ready::Image(egui::ColorImage::from_rgba_unmultiplied(
                size,
                image.into_rgba8().as_raw(),
            ))
        }
        Kind::Table => {
            let table: StoredTable = serde_json::from_slice(&bytes)
                .map_err(|error| format!("the canvas's copy is not a table: {error}"))?;
            Ready::Table(ShownTable::of(&table))
        }
        Kind::Styled => {
            let spans = read_styled(&bytes).map_err(|failure| failure.message)?;
            Ready::Styled(ShownStyled::of(&spans, SHOWN_CHARS))
        }
        Kind::Code => {
            let view = read_code(&bytes).map_err(|failure| failure.message)?;
            Ready::Code(ShownCode::of(&view))
        }
        Kind::Draw => {
            let drawing = read_draw(&bytes).map_err(|failure| failure.message)?;
            Ready::Draw(match motion {
                Some(motion) => ShownDrawing::moved_by(&drawing, motion),
                None => ShownDrawing::of(&drawing),
            })
        }
    })
}

/// The first `most` characters of `text`, and how many bytes follow them.
fn first_chars(mut text: String, most: usize) -> (String, usize) {
    let Some((end, _)) = text.char_indices().nth(most) else {
        return (text, 0);
    };
    let more = text.len() - end;
    text.truncate(end);
    text.shrink_to_fit();
    (text, more)
}

/// How many boards drawn ago, at most, an item's live document was last drawn for it to be kept.
const LIVE_KEPT_FRAMES: u64 = 64;

/// The document an item's live `markdown` gave last ([`Shown::draw_live`]): its text, its first [`SHOWN_CHARS`]
/// characters parsed, how many bytes follow them, and the frame that last drew it.
struct LiveDocument {
    text: String,
    blocks: Vec<Block>,
    more: usize,
    drawn: u64,
}

impl LiveDocument {
    /// The document `text`, parsed, as the frame `frame` draws it.
    fn of(text: &str, frame: u64) -> Self {
        let (source, more) = first_chars(text.to_owned(), SHOWN_CHARS);
        let blocks = markdown::parse(&source);
        // Kept once, as a text of a board's state is shown whole.
        let text = if more == 0 { source } else { text.to_owned() };
        Self {
            text,
            blocks,
            more,
            drawn: frame,
        }
    }
}

/// A content as the window has it, about how many bytes it holds, and the frame that last drew it.
struct Kept {
    entry: Entry,
    bytes: usize,
    drawn: u64,
}

/// The contents the window has ready, by hash and kind.
#[derive(Resource, Default)]
pub struct Shown {
    entries: HashMap<Key, Kept>,
    /// The document each item's live `markdown` gave last, by its board, as the salt of the board's controls names
    /// it ([`Controls::salt`]), and its id: one for each item drawn, however often its text changes.
    live: HashMap<(egui::Id, Id), LiveDocument>,
    frame: u64,
    /// The session and the board whose items the pass draws, which name their scenes' stages
    /// ([`Shown::on_board`]).
    board: Option<(Id, Id)>,
    /// The factor the layers being drawn narrow what they hold by, when they narrow it ([`Shown::draw_layers`]): the
    /// 8 points above each item in them narrow with them, as an image does, so that what a place was sized to hold
    /// still fits it.
    narrowed: Option<f32>,
    /// The words of the item being drawn whose content cannot be shown, whole, where its place cut them, with the
    /// place ([`draw_image`]): what the pointer over the place shows, over the item's click ([`Shown::draw_whole`]).
    cut_words: Option<(egui::Rect, String)>,
    /// While a layers node is drawn, the badges of the notes of the items in its layers, held until its last layer is
    /// drawn, so that no layer drawn later covers one ([`Shown::draw_layers`], canvas #62); none otherwise.
    laid: Option<Vec<LaidBadge>>,
}

impl Shown {
    /// Notes that the items drawn next are those of `board` of `session`, which name the stages of its scenes.
    pub fn on_board(&mut self, session: &Id, board: &Id) {
        if self
            .board
            .as_ref()
            .is_none_or(|(on_session, on_board)| on_session != session || on_board != board)
        {
            self.board = Some((session.clone(), board.clone()));
        }
    }

    /// Takes in what the loaders have made ready since the last frame: an image becomes a texture of `ctx`.
    pub fn take_ready(&mut self, loader: &Loader, ctx: &egui::Context) {
        let ready: Vec<_> = loader
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect();
        for ((hash, kind, motion), made) in ready {
            let entry = match made {
                Ok(Ready::Text { shown, more }) => Entry::Text { shown, more },
                Ok(Ready::Markdown { blocks, more }) => Entry::Markdown { blocks, more },
                Ok(Ready::Image(image)) => Entry::Image(ctx.load_texture(
                    format!("content-{hash}"),
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                Ok(Ready::Table(table)) => Entry::Table(table),
                Ok(Ready::Styled(styled)) => Entry::Styled(styled),
                Ok(Ready::Code(code)) => Entry::Code(code),
                Ok(Ready::Draw(drawing)) => Entry::Draw(Arc::new(drawing)),
                Err(why) => {
                    warn!("content {hash} cannot be shown: {why}");
                    Entry::Failed {
                        why,
                        at: Instant::now(),
                    }
                }
            };
            let bytes = entry.bytes();
            self.entries.insert(
                (hash, kind, motion),
                Kept {
                    entry,
                    bytes,
                    drawn: self.frame,
                },
            );
        }
    }

    /// Whether a content it was asked to draw is still being made ready.
    pub fn waiting(&self) -> bool {
        self.entries
            .values()
            .any(|kept| matches!(kept.entry, Entry::Loading))
    }

    /// Draws a board's items as its layout places them, or one under another when it has none; the items a layout
    /// does not name follow below it, in the order they were put. Each content not yet asked for is asked for, and
    /// again one that failed [`RETRY_AFTER`] ago or more; an image only while its place is in sight. Each control is
    /// drawn by `controls`, with the board's values, which takes what the person changes through it, and each item's
    /// place is noted there ([`Controls::placed`]).
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        items: &[HeldItem],
        layout: Option<&Node>,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) {
        self.draw_in(ui, items, layout, None, loader, controls, true);
    }

    /// Draws a board's items as [`Shown::draw`] does, the layout's root given `room` points of height, as the window
    /// gives a board whose layout holds a `scroll` node the height below its heading: a column with a height gives
    /// the nodes in it that hold a `scroll` node the height the others leave ([`Shown::draw_shared_column`]), a row
    /// with a height gives it to each of its cells, and a `scroll` node with no height given is as tall as its
    /// content, up to `room`. A root that takes no height ([`takes_room`]) is as tall as its content.
    pub fn draw_filling(
        &mut self,
        ui: &mut egui::Ui,
        items: &[HeldItem],
        layout: &Node,
        room: f32,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) {
        self.draw_in(ui, items, Some(layout), Some(room), loader, controls, true);
    }

    /// Draws the layout's node `node` alone, as [`Shown::draw_filling`] draws a layout, given `room` points of height,
    /// without the items it does not name: the full view's page (canvas #52), a `pages` node that gives the size of
    /// its page, of a board whose other items stay out of it.
    pub fn draw_node_alone(
        &mut self,
        ui: &mut egui::Ui,
        items: &[HeldItem],
        node: &Node,
        room: f32,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) {
        self.draw_in(ui, items, Some(node), Some(room), loader, controls, false);
    }

    /// Draws one item alone, as [`Shown::draw`] draws a board of that one item and no layout, but given `room` points
    /// of height, when given, in place of the screen's: a feed takes the height its room leaves it. A snapshot's frame
    /// under a band is so drawn as a picture of the frame's size would be (canvas #51).
    pub fn draw_alone(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) {
        self.frame += 1;
        self.draw_placed(ui, item, room, loader, controls);
        self.trim();
    }

    /// Draws the board's items as its `layout` places them, given `room`, and, when `others` says so, the items it
    /// does not name below it.
    #[allow(clippy::too_many_arguments)]
    fn draw_in(
        &mut self,
        ui: &mut egui::Ui,
        items: &[HeldItem],
        layout: Option<&Node>,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
        others: bool,
    ) {
        self.frame += 1;
        match layout {
            Some(layout) => {
                let by_id: HashMap<&Id, &HeldItem> =
                    items.iter().map(|item| (&item.id, item)).collect();
                let path = controls.salt().with("layout");
                let mut laying = Laying {
                    items: &by_id,
                    loader,
                    window: room.unwrap_or_else(|| ui.ctx().content_rect().height()),
                    controls,
                    shown: HashMap::new(),
                    fades: HashMap::new(),
                    slides: HashMap::new(),
                    ctx: ui.ctx().clone(),
                };
                self.draw_node(ui, layout, room, path, &mut laying);
                if others {
                    let named: HashSet<&Id> = layout.items().into_iter().collect();
                    for item in items.iter().filter(|item| !named.contains(&item.id)) {
                        self.draw_placed(ui, item, None, loader, laying.controls);
                    }
                }
            }
            None => {
                for item in items {
                    self.draw_placed(ui, item, None, loader, controls);
                }
            }
        }
        self.trim();
    }

    /// Draws one node of a layout: a column's nodes one under another, each at the height its content needs, a
    /// row's side by side, each its share of the width by weight, the page of a `pages` node that its value says, a
    /// scrolling region, layers over one another, and an item where it stands. The `ui` a node is drawn in lays out
    /// top down: the board, or the place of one node of a row or of layers. `room` is the height the node is given,
    /// which it takes only when it holds a `scroll` node ([`takes_room`]): the spacing after it within it, so that
    /// what it draws ends that spacing above `room`, and what follows it in a column starts at `room`. `path` names
    /// it among the board's nodes, for what it keeps from one pass to the next, such as how far a scrolling region is
    /// scrolled.
    fn draw_node(
        &mut self,
        ui: &mut egui::Ui,
        node: &Node,
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let guard = laying.shows(node);
        if !guard.holds() {
            // A node its `shown` hides draws nothing, nor any item in it, which is noted as not drawn.
            for id in node.items() {
                laying.controls.hide(id, guard);
            }
            return;
        }
        match laying.fades.get(&std::ptr::from_ref(node)).copied() {
            None => self.draw_node_shown(ui, node, room, path, laying),
            // Fading in: drawn as it is, fainter.
            Some((opacity, false)) => {
                ui.scope(|ui| {
                    ui.multiply_opacity(opacity);
                    self.draw_node_shown(ui, node, room, path, laying);
                });
            }
            // Fading out: in its room, fainter, taking nothing; it is not there for the stand-in.
            Some((opacity, true)) => {
                for id in node.items() {
                    laying.controls.hide(id, Guard::False);
                }
                self.draw_leaving(
                    ui,
                    opacity,
                    path.with("leaving"),
                    laying,
                    |shown, ui, laying| {
                        // The laying it leaves with works its `shown` out afresh, which hides it: it keeps the room
                        // the column gave it until it has faded.
                        laying.shown.insert(std::ptr::from_ref(node), Guard::Holds);
                        shown.draw_node_shown(ui, node, room, path, laying);
                    },
                );
            }
        }
    }

    /// Draws `node`, which is shown, as [`Shown::draw_node`] says.
    fn draw_node_shown(
        &mut self,
        ui: &mut egui::Ui,
        node: &Node,
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let room = room.filter(|_| takes_room(node, laying));
        match &node.part {
            // The board checks a layout as it is set, and removing an item takes it out of the layout; a layout read
            // back from disk is not checked again, so an item it names that the board lacks is passed over.
            Part::Item(id) => {
                if let Some(&item) = laying.items.get(id) {
                    self.draw_placed(ui, item, room, laying.loader, laying.controls);
                }
            }
            Part::Column(children) => match room {
                Some(room) => self.draw_shared_column(ui, children, room, path, laying),
                None => {
                    for (index, child) in children.iter().enumerate() {
                        self.draw_node(ui, child, None, path.with(index), laying);
                    }
                }
            },
            Part::Row(children) => self.draw_row(ui, children, room, path, laying),
            Part::Pages { pages, page } => {
                let shown = laying.page_of(node, page, pages.len());
                match laying.slides.get(&std::ptr::from_ref(node)).copied() {
                    Some((from, t)) if from != shown && from < pages.len() => {
                        self.draw_slide(ui, pages, (from, shown), t, room, path, laying);
                    }
                    _ => {
                        if let Some(child) = pages.get(shown) {
                            self.draw_node(ui, child, room, path.with(shown), laying);
                        }
                    }
                }
            }
            Part::Scroll(child) => self.draw_scroll(ui, child, room, path, laying),
            Part::Layers(children) => self.draw_layers(ui, children, room, path, laying),
        }
    }

    /// Draws a pages node's slide from the page `from` to the page `to`, `t` of the way, eased: side by side across
    /// the node's width, the new page coming in from the right on a turn to a higher page as the old one leaves to the
    /// left, the other way to a lower one, each cut at the node's sides. The old page takes nothing
    /// ([`Shown::draw_leaving`]), and the node is as tall as the taller of the two.
    #[allow(clippy::too_many_arguments)]
    fn draw_slide(
        &mut self,
        ui: &mut egui::Ui,
        pages: &[Node],
        (from, to): (usize, usize),
        t: f32,
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let top_left = ui.cursor().min;
        let width = ui.available_width().max(0.0);
        let bottom = ui.max_rect().bottom().max(top_left.y);
        let clip = ui.clip_rect();
        let side = egui::Rect::from_x_y_ranges(top_left.x..=top_left.x + width, clip.y_range());
        let way = if to > from { 1.0 } else { -1.0 };
        let mut lowest = top_left.y;
        let place = |ui: &mut egui::Ui, offset: f32| {
            let start = top_left + egui::vec2(offset, 0.0);
            let mut page_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_max(
                        start,
                        egui::pos2(start.x + width, bottom),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            page_ui.set_clip_rect(side.intersect(clip));
            page_ui.set_width(width);
            page_ui
        };
        let mut leaving_ui = place(ui, -way * t * width);
        self.draw_leaving(
            &mut leaving_ui,
            1.0,
            path.with(("slide", from)),
            laying,
            |shown, ui, laying| shown.draw_node(ui, &pages[from], room, path.with(from), laying),
        );
        lowest = lowest.max(leaving_ui.min_rect().bottom());
        let mut coming_ui = place(ui, way * (1.0 - t) * width);
        self.draw_node(&mut coming_ui, &pages[to], room, path.with(to), laying);
        lowest = lowest.max(coming_ui.min_rect().bottom());
        ui.advance_cursor_after_rect(egui::Rect::from_min_max(
            top_left,
            egui::pos2(top_left.x + width, lowest),
        ));
    }

    /// Draws what leaves the page in a transition, by `draw`, at `opacity`: with controls that take nothing
    /// ([`Controls::leaving`]), under a cover that takes the pointer, so that a press on it reaches nothing beneath.
    fn draw_leaving(
        &mut self,
        ui: &mut egui::Ui,
        opacity: f32,
        id: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
        draw: impl FnOnce(&mut Self, &mut egui::Ui, &mut Laying<'_, '_, '_>),
    ) {
        let mut controls = laying.controls.leaving();
        let mut leaving = Laying {
            items: laying.items,
            loader: laying.loader,
            controls: &mut controls,
            window: laying.window,
            shown: HashMap::new(),
            fades: HashMap::new(),
            slides: HashMap::new(),
            ctx: laying.ctx.clone(),
        };
        let drawn = ui.scope(|ui| {
            ui.multiply_opacity(opacity);
            draw(self, ui, &mut leaving);
        });
        let cover = drawn.response.rect.intersect(ui.clip_rect());
        if cover.is_positive() {
            ui.interact(cover, id.with("cover"), egui::Sense::click_and_drag());
        }
    }

    /// Draws a column that has `room` points of height: its nodes one under another, those that hold a `scroll`
    /// node ([`takes_room`]) sharing by weight the height the others leave, and the others at the height their
    /// content needs. What the others take is known once they are drawn, and those below a shared node come after
    /// it: the column keeps what they took in the pass before, and asks egui for another pass, in the same frame,
    /// when that changed ([`egui::Context::request_discard`]), so that no frame shows them out of place and none is
    /// added. Each of the others counts by its own height and the spacing after it, and what the shared nodes drew
    /// never counts: so the figure is right after one pass at any depth, as a column nested in a shared node keeps a
    /// figure of its own. A share is never below 0: what does not fit then is reached by scrolling the board.
    fn draw_shared_column(
        &mut self,
        ui: &mut egui::Ui,
        children: &[Node],
        room: f32,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let shared: Vec<bool> = children
            .iter()
            .map(|child| takes_room(child, laying))
            .collect();
        let key = path.with("others");
        let others_took: f32 = ui.data(|data| data.get_temp(key)).unwrap_or(0.0);
        let left = (room - others_took).max(0.0);
        let mut shares = shares(
            children
                .iter()
                .zip(&shared)
                .filter(|(_, shared)| **shared)
                .map(|(child, _)| child.weight)
                .collect(),
        )
        .into_iter();
        let mut others = 0.0;
        for (index, (child, shared)) in children.iter().zip(&shared).enumerate() {
            if *shared {
                let height = left * shares.next().unwrap_or(0.0) as f32;
                self.draw_node(ui, child, Some(height), path.with(index), laying);
            } else {
                let top = ui.cursor().min.y;
                self.draw_node(ui, child, None, path.with(index), laying);
                others += (ui.cursor().min.y - top).max(0.0);
            }
        }
        if (others - others_took).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(key, others));
            let ctx = ui.ctx();
            let passes = ctx.options(|options| options.max_passes.get());
            if ctx.current_pass_index() + 1 < passes {
                ctx.request_discard(
                    "the height a column shares with its scrolling regions changed",
                );
            } else {
                // No pass is left in this frame: the next frame draws the column with what was measured.
                ctx.request_repaint();
            }
        }
    }

    /// Draws a scrolling region: its node in an area that scrolls up and down, from its top when it was not
    /// scrolled, as tall as its `room` but for the spacing after it when it is given that, and otherwise as tall as
    /// its content, up to the window's height. How far it is scrolled is kept by its `path`, so that it stays from
    /// one pass to the next.
    fn draw_scroll(
        &mut self,
        ui: &mut egui::Ui,
        child: &Node,
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let area = egui::ScrollArea::vertical()
            .id_salt(path)
            .auto_shrink([false, room.is_none()]);
        let area = match room {
            Some(room) => {
                let height = within(ui, room);
                area.min_scrolled_height(height).max_height(height)
            }
            None => area.max_height(laying.window),
        };
        area.show(ui, |ui| {
            self.draw_node(ui, child, None, path.with("scroll"), laying);
        });
    }

    /// Draws layers: each node in the same place, one after another, so that each later one is drawn over those
    /// before it. A node with neither `at` nor `size` fills the place, from its top left corner and across its width,
    /// with the place's `room` when it has one; one with `at` starts there, in points from the place's top left
    /// corner, and one with `size` is that large, its content cut at its edges. The place is as wide as the room it
    /// is drawn in, and as tall as the tallest of its nodes, or as its `room` but for the spacing after it.
    ///
    /// Layers whose nodes' `at` and `size` reach past the room's width are narrowed to it, keeping their shape, as an
    /// image too wide for its room is ([`layers_scale`]): each node's `at` and `size` by the same factor, so that a
    /// composition of pictures, or a map with pins at points of it, stays whole and in register in any window. What
    /// the nodes hold is laid out in their narrowed places as anywhere: an image or a drawing narrows with its place,
    /// and so do the 8 points above each item, while words keep their font size.
    fn draw_layers(
        &mut self,
        ui: &mut egui::Ui,
        children: &[Node],
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        let top_left = ui.cursor().min;
        let width = ui.available_width().max(0.0);
        let right = top_left.x + width;
        let bottom = ui.max_rect().bottom().max(top_left.y);
        let clip = ui.clip_rect();
        let mut lowest = top_left.y + room.map_or(0.0, |room| within(ui, room));
        let shown: Vec<bool> = children
            .iter()
            .map(|child| laying.shows(child).holds())
            .collect();
        let scale = layers_scale(
            children
                .iter()
                .zip(&shown)
                .filter(|(_, shown)| **shown)
                .map(|(child, _)| child),
            width,
        );
        // What the layers hold narrows with them, the space above each item too ([`Shown::draw_item`]).
        let outer = self.narrowed;
        if scale < 1.0 {
            self.narrowed = Some(outer.unwrap_or(1.0) * scale);
        }
        // The outermost layers node holds the badges of what every layer in it holds, nested layers' too, and draws
        // them once its last layer is drawn, over all of them (canvas #62).
        let outermost = self.laid.is_none();
        if outermost {
            self.laid = Some(Vec::new());
        }
        for (index, child) in children.iter().enumerate() {
            if !shown[index] {
                // A node its `shown` hides takes no place, even one with a size of its own.
                self.draw_node(ui, child, None, path.with(index), laying);
                continue;
            }
            let at = child.at.map_or(egui::Vec2::ZERO, |[x, y]| {
                egui::vec2(x as f32, y as f32) * scale
            });
            let start = top_left + at;
            let (place, room) = match child.size {
                // The room of a node in a place of its own size: what it draws ends at the place's bottom.
                Some([w, h]) => (
                    egui::Rect::from_min_size(start, egui::vec2(w as f32, h as f32) * scale),
                    Some(h as f32 * scale + ui.spacing().item_spacing.y),
                ),
                None => (
                    egui::Rect::from_min_max(
                        start,
                        egui::pos2(right.max(start.x), bottom.max(start.y)),
                    ),
                    room.filter(|_| child.at.is_none()),
                ),
            };
            let mut place_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(place)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            let cut = match child.size {
                Some(_) => place,
                None => egui::Rect::from_x_y_ranges(place.x_range(), clip.y_range()),
            };
            place_ui.set_clip_rect(cut.intersect(clip));
            place_ui.set_width(place.width());
            self.draw_node(&mut place_ui, child, room, path.with(index), laying);
            lowest = lowest.max(place_ui.min_rect().bottom());
            if child.size.is_some() {
                lowest = lowest.max(place.bottom());
            }
        }
        self.narrowed = outer;
        if outermost {
            let laid = self.laid.take().unwrap_or_default();
            place_badges(ui, laid, laying.controls);
        }
        ui.advance_cursor_after_rect(egui::Rect::from_min_max(
            top_left,
            egui::pos2(right, lowest),
        ));
    }

    /// Draws a row: each node in a cell of its share of the width, side by side, as egui's own columns are laid out.
    /// A cell's place follows from the shares alone, and what is wider than its cell is cut at the cell's sides, so
    /// that it never pushes the next cell over the board's edge. A row given `room`, as one that holds a `scroll`
    /// node is in a column with a height ([`takes_room`]), is that tall, and gives each cell that height: a node that
    /// takes it fills its cell, and the others keep the height of their content, at the top of the row.
    fn draw_row(
        &mut self,
        ui: &mut egui::Ui,
        children: &[Node],
        room: Option<f32>,
        path: egui::Id,
        laying: &mut Laying<'_, '_, '_>,
    ) {
        // A node its `shown` hides takes no cell: the others share the row as though it were not there.
        let (shown, hidden): (Vec<_>, Vec<_>) = children
            .iter()
            .enumerate()
            .partition(|(_, child)| laying.shows(child).holds());
        for (index, child) in hidden {
            self.draw_node(ui, child, None, path.with(index), laying);
        }
        let gap = ui.spacing().item_spacing.x;
        let gaps = gap * shown.len().saturating_sub(1) as f32;
        let full = ui.available_width().max(0.0);
        let across = (full - gaps).max(0.0);
        let top_left = ui.cursor().min;
        let bottom = match room {
            Some(room) => top_left.y + within(ui, room),
            None => ui.max_rect().bottom().max(top_left.y),
        };
        let clip = ui.clip_rect();
        let mut left = top_left.x;
        let mut lowest = top_left.y + room.map_or(0.0, |room| within(ui, room));
        let weights = shown.iter().map(|(_, child)| child.weight).collect();
        for ((index, child), share) in shown.into_iter().zip(shares(weights)) {
            let width = (f64::from(across) * share) as f32;
            let cell = egui::Rect::from_min_max(
                egui::pos2(left, top_left.y),
                egui::pos2(left + width, bottom),
            );
            let mut cell_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cell)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            cell_ui.set_clip_rect(
                egui::Rect::from_x_y_ranges(cell.x_range(), clip.y_range()).intersect(clip),
            );
            cell_ui.set_width(width);
            self.draw_node(&mut cell_ui, child, room, path.with(index), laying);
            lowest = lowest.max(cell_ui.min_rect().bottom());
            left += width + gap;
        }
        // A row whose gaps alone are wider than the board has cells of no width past its edge; the row still takes
        // no more than the board's width, so that what follows it keeps that width.
        ui.advance_cursor_after_rect(egui::Rect::from_min_max(
            top_left,
            egui::pos2(top_left.x + full, lowest),
        ));
    }

    /// Draws one item as [`Shown::draw_item`] does, and notes where it was drawn ([`Controls::placed`]): from where it
    /// starts to the bottom of what it drew, across the room it was drawn in. A marked item is framed round what it
    /// drew, its title, its content or control and its caption, not round the rest of its room, as a button's share of
    /// a row (canvas #59, [`Controls::marked`], [`draw_frame`]). An item that is no control and has a `do` takes a
    /// click there ([`Controls::clickable`]), an image's telling the pixel its press fell on while the picture is
    /// there; over that click, the pointer over one of the image's marks shows the mark's whole words, and over a code
    /// view's line its marks' words; and a styled text's links each take a click of their own, which runs the link's
    /// actions in place of the `do` ([`Controls::links`]). While the person picks a spot for a note, a click anywhere
    /// on the item picks it in place of all that ([`Controls::pickable`]). Over everything else go its notes' pins and
    /// badge ([`draw_notes`]), the badge of an item in layers once their last layer is drawn ([`place_badges`]), and,
    /// on a page that shows how the board stands with its agent, the mark of its latest send
    /// ([`crate::heard::draw_mark`]), which the badge keeps clear of: just before the first line of its title, which
    /// keeps room for it there ([`keeps_mark_room`]), and at the top right corner of its control, or, for an item
    /// without a title, of the picture, the drawing or the view a click reaches, or of what it drew (canvas #63).
    fn draw_placed(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) {
        let guard = controls.shows_item(item);
        match item_fade(ui.ctx(), controls, item, guard) {
            None if !guard.holds() => {
                // An item its `shown` hides draws nothing and takes no room; it is noted as not drawn.
                controls.hide(&item.id, guard);
            }
            None => {
                self.draw_shown(ui, item, room, loader, controls);
            }
            // Fading in: drawn as it is, fainter, and taking its room at once.
            Some((_, t)) if guard.holds() => {
                ui.scope(|ui| {
                    ui.multiply_opacity(t);
                    self.draw_shown(ui, item, room, loader, controls);
                });
            }
            // Fading out: in its room until it has faded, taking nothing; it is not there for the stand-in. The cover
            // that keeps a click from what lies under it is cut at its clip edges as its drawing is, so that a click
            // on the part they cut away reaches what lies under it, as it does while the item is shown.
            Some((_, t)) => {
                controls.hide(&item.id, guard);
                let mut leaving = controls.leaving();
                let drawn = ui.scope(|ui| {
                    ui.multiply_opacity(1.0 - t);
                    self.draw_shown(ui, item, room, loader, &mut leaving)
                });
                let cover = drawn
                    .response
                    .rect
                    .intersect(ui.clip_rect())
                    .intersect(drawn.inner);
                if cover.is_positive() {
                    ui.interact(
                        cover,
                        controls.salt().with(("leaving", item.id.as_str())),
                        egui::Sense::click_and_drag(),
                    );
                }
            }
        }
    }

    /// Draws `item`, which is shown, as [`Shown::draw_placed`] says: within its clip edges when it gives any
    /// ([`Shown::draw_clipped`]), and whole otherwise, as an item always was. Gives back what its edges leave of the
    /// page: the rect they cut its box to, or all of it for an item without them.
    fn draw_shown(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) -> egui::Rect {
        match controls.clip_of(item) {
            Some(clip) => self.draw_clipped(ui, item, room, loader, controls, clip),
            None => {
                self.draw_whole(ui, item, room, loader, controls, false);
                egui::Rect::EVERYTHING
            }
        }
    }

    /// Draws `item` within the edges `clip` (canvas #24), fractions of its box, the box a mark frames
    /// ([`Shown::draw_whole`]): all it draws, its title, caption, frame, notes and mark included, is cut at them, and
    /// nothing of it outside them takes the pointer, so that a click there reaches what lies under it.
    ///
    /// The box is known only once the item is drawn, and egui takes a widget's place as it is drawn. So the item is
    /// drawn in a `ui` cut at the edges of the box it had in the pass before, which its widgets take the pointer within
    /// (none in the first pass, which takes no input, as egui answers the pointer with the places of the pass before),
    /// and every shape it drew is then cut at the edges of its box as it is now, so that the pass draws exactly what
    /// the edges leave, a snapshot's too. A box that moved asks egui for a repaint, so that the places its widgets
    /// take the pointer in follow it; egui answers one request with two more passes, and a box that stays asks for
    /// none, so the window rests once the box does. Widgets that cull what they draw against the `ui`'s clip do so
    /// against the box of the pass before: in a pass where the box moved, a strip as wide as the move may be missing
    /// along a cut edge, and an image whose old clip shows none of it is not drawn, until the next pass mends it, as a
    /// snapshot, which settles over a few frames, never shows. Gives back the rect the edges cut the box to.
    #[allow(clippy::too_many_arguments)]
    fn draw_clipped(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
        clip: Clip,
    ) -> egui::Rect {
        let key = controls.salt().with(("clip", item.id.as_str()));
        let before: Option<egui::Rect> = ui.data(|data| data.get_temp(key));
        let layer = ui.layer_id();
        let first = ui
            .ctx()
            .graphics(|graphics| graphics.get(layer).map_or(0, |shapes| shapes.next_idx().0));
        let outside = ui.clip_rect();
        let held = self.laid.as_ref().map_or(0, Vec::len);
        let bounds = ui
            .scope(|ui| {
                if let Some(before) = before {
                    ui.set_clip_rect(clip.of(before).intersect(outside));
                }
                self.draw_whole(ui, item, room, loader, controls, true)
            })
            .inner;
        let cut = clip.of(bounds);
        // A badge the item's layers hold to draw later is cut at its edges as what it drew now is.
        if let Some(laid) = &mut self.laid {
            for badge in laid.iter_mut().skip(held) {
                badge.clip = badge.clip.intersect(cut);
            }
        }
        ui.ctx().graphics_mut(|graphics| {
            let shapes = graphics.entry(layer);
            for index in first..shapes.next_idx().0 {
                shapes.mutate_shape(egui::layers::ShapeIdx(index), |shape| {
                    shape.clip_rect = shape.clip_rect.intersect(cut);
                });
            }
        });
        if before != Some(bounds) {
            ui.data_mut(|data| data.insert_temp(key, bounds));
            ui.ctx().request_repaint();
        }
        cut
    }

    /// Draws `item`, which is shown, whole, and gives back its box: the rect a mark frames, round what it drew, its
    /// title, its content or control and its caption, across no more than the room it was drawn in. `clipped` says
    /// that it is drawn within its clip edges ([`Shown::draw_clipped`]), which cut what it draws at fractions of that
    /// box: its notes' badge then goes over the box's corner, where it stays as the edges move, rather than beside it,
    /// where an edge would cut it away ([`badge_of`]).
    fn draw_whole(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
        clipped: bool,
    ) -> egui::Rect {
        let top_left = ui.cursor().min;
        let width = ui.available_width().max(0.0);
        // In a scope of its own, whose rect grows with what the item draws, and not with the width of its room.
        let drawn = ui.scope(|ui| self.draw_item(ui, item, room, loader, controls));
        let (image, over, title_line) = drawn.inner;
        let cut_words = self.cut_words.take();
        let bottom = ui.min_rect().bottom().max(top_left.y);
        let rect = egui::Rect::from_min_max(top_left, egui::pos2(top_left.x + width, bottom));
        controls.placed(&item.id, rect, ui.clip_rect());
        let bounds = drawn.response.rect.intersect(rect);
        if controls.marked(item) {
            draw_frame(ui, bounds);
        }
        // An item that is no control runs its `do` as the person clicks anywhere on it.
        if !matches!(item.content, HeldContent::Control(_)) {
            let surface = match (&image, &over) {
                (Some(image), _) => Some(Surface::Image {
                    place: image.place,
                    ready: image.ready,
                }),
                (None, Some(Over::Drawn(drawn))) => Some(Surface::Drawing(drawn)),
                (None, Some(Over::Scene(viewed))) => Some(Surface::Scene(&viewed.view)),
                _ => None,
            };
            controls.clickable(ui, item, rect, surface);
        }
        // Over the click, which egui would let hover nothing under it, the words of the mark the pointer is over.
        if let Some(Picture {
            place,
            over_click: Some(words),
            ..
        }) = &image
        {
            let over = ui.interact(
                *place,
                controls.salt().with(("marks", item.id.as_str())),
                egui::Sense::hover(),
            );
            if let Some(words) = words {
                over.on_hover_text(egui::RichText::from(cut(words, SHOWN_LABEL_CHARS)));
            }
        }
        match &over {
            // And over the click too, the words of the marks of the code view's line the pointer is over.
            Some(Over::Words(line, words)) => {
                ui.interact(
                    *line,
                    controls.salt().with(("code-marks", item.id.as_str())),
                    egui::Sense::hover(),
                )
                .on_hover_text(egui::RichText::from(cut(words, SHOWN_LABEL_CHARS)));
            }
            // And over it, a styled text's links, which a click runs in place of the `do`.
            Some(Over::Links(linked)) => controls.links(ui, item, linked),
            // And over the click too, the tip of the drawing's shape the pointer is over.
            Some(Over::Drawn(drawn))
                if drawn
                    .ready
                    .as_ref()
                    .is_some_and(|(drawing, _)| drawing.has_tips()) =>
            {
                let over = ui.interact(
                    drawn.place,
                    controls.salt().with(("tips", item.id.as_str())),
                    egui::Sense::hover(),
                );
                if let Some(tip) = over.hover_pos().and_then(|at| drawn.tip_at(at)) {
                    over.on_hover_text(egui::RichText::from(cut(&tip, SHOWN_LABEL_CHARS)));
                }
            }
            Some(Over::Drawn(_) | Over::Scene(_)) | None => {}
        }
        let viewed = match &over {
            Some(Over::Scene(viewed)) => Some(viewed),
            _ => None,
        };
        let surface = match (&image, viewed) {
            (Some(image), _) => Some(Surface::Image {
                place: image.place,
                ready: image.ready,
            }),
            (None, Some(viewed)) => Some(Surface::Scene(&viewed.view)),
            (None, None) => None,
        };
        controls.pickable(ui, item, rect, surface);
        // Over the click and the picking too, but under the notes' pins and badge, which show their own words: the
        // words of a content that cannot be shown, whole, where its place cut them.
        if let Some((place, words)) = cut_words {
            ui.interact(
                place,
                controls.salt().with(("cut-words", item.id.as_str())),
                egui::Sense::hover(),
            )
            .on_hover_text(egui::RichText::from(cut(&words, SHOWN_LABEL_CHARS)));
        }
        if !controls.notes_on(&item.id).is_empty()
            && let Some((count, words)) = draw_notes(ui, item, (image.as_ref(), viewed), controls)
        {
            let badge = LaidBadge {
                at: Badge {
                    drawn: bounds,
                    place: rect,
                    beside: !clipped,
                    // An item without a title shows the mark of its latest send on that corner: a control, and one
                    // that sends.
                    mark: title_line.is_none()
                        && (keeps_mark_room(item)
                            || matches!(item.content, HeldContent::Control(_))),
                },
                count,
                words,
                item: item.id.clone(),
                clip: ui.clip_rect(),
                opacity: ui.opacity(),
                live: controls.takes_input(),
            };
            // In layers, the badge waits for the last layer to be drawn, so that none drawn later covers it.
            match &mut self.laid {
                Some(laid) => laid.push(badge),
                None => place_badges(ui, vec![badge], controls),
            }
        }
        if let Some(mark) = controls.mark_of(&item.id) {
            // Without a title, on the corner of its control, or of the picture, the drawing or the view a click
            // reaches; else of what it drew, not of its whole place, which a wide column stretches far past its words,
            // as a click on such an item takes its whole place (canvas #63).
            let corner = controls
                .control_rect(&item.id)
                .filter(|place| *place != rect)
                .unwrap_or(bounds);
            let centre = match title_line {
                Some(line) => crate::heard::at_line_start(line),
                None => crate::heard::on_corner(corner),
            };
            crate::heard::draw_mark(ui.painter(), centre, mark, ui.visuals());
        }
        bounds
    }

    /// Draws one item: its title, its content or its control, and its caption, one under another, each as its live
    /// property gives it when it has one ([`Controls::title_of`], [`Shown::draw_live`]). An image's marks are drawn
    /// over its picture once that is there ([`draw_marks`]), and the pointer over one shows its whole words in place
    /// of the image's own (`alt`). The title of an item that keeps room for the mark of its latest send starts past
    /// that room, whether a mark shows or not ([`keeps_mark_room`]). Gives back an image as it is drawn ([`Picture`]),
    /// what goes over the content: the line of a code view the pointer is over with its marks' words, or where a
    /// styled text drew its links ([`draw_entry`]); and where the first line of a title that keeps that room runs:
    /// across the item's whole width, as high as the line.
    fn draw_item<'i>(
        &mut self,
        ui: &mut egui::Ui,
        item: &'i HeldItem,
        room: Option<f32>,
        loader: &Loader,
        controls: &mut Controls<'_>,
    ) -> (Option<Picture<'i>>, Option<Over>, Option<egui::Rect>) {
        let (mut image, mut over, mut title_line) = (None, None, None);
        let top = ui.cursor().min.y;
        // 8 points above the item, fewer in layers that narrow it ([`Shown::draw_layers`]).
        ui.add_space(8.0 * self.narrowed.unwrap_or(1.0));
        if let Some(title) = &controls.title_of(item) {
            let size = egui::TextStyle::Body.resolve(ui.style()).size * 1.2;
            let words = egui::Label::new(
                egui::RichText::new(cut(title, SHOWN_LABEL_CHARS))
                    .strong()
                    .size(size),
            )
            .wrap();
            if keeps_mark_room(item) {
                let (at, width) = (ui.cursor().min, ui.available_width());
                // The title's font, as the label picks it: the page's, at the title's size.
                let mut font = egui::FontSelection::Default.resolve(ui.style());
                font.size = size;
                let height = ui.ctx().fonts_mut(|fonts| fonts.row_height(&font));
                let mut words_place = ui.available_rect_before_wrap();
                words_place.min.x += crate::heard::MARK_ROOM.min(width);
                ui.scope_builder(egui::UiBuilder::new().max_rect(words_place), |ui| {
                    ui.add(words);
                });
                title_line = Some(egui::Rect::from_min_size(at, egui::vec2(width, height)));
            } else {
                ui.add(words);
            }
        }
        match &item.content {
            HeldContent::Image {
                width, height, alt, ..
            } => {
                let size = image_size(*width, *height, ui.available_width());
                let (place, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                // In sight means at least a point of the place shows. egui counts a rect that only touches the clip
                // as visible: a place of no size, or one that overflows a cell of no width, would be decoded and
                // never seen.
                let seen = place.intersect(ui.clip_rect());
                let (mut ready, mut over_click, mut pins, mut marked) =
                    (false, None, Vec::new(), None);
                if ui.is_visible() && seen.width() >= 1.0 && seen.height() >= 1.0 {
                    let entry = self.kept(&item.content, None, loader);
                    // The marks, the notes' pins and a click's pixel, only over the picture: not over the patch of one
                    // still loading, or one that failed.
                    ready = matches!(entry, Entry::Image(_));
                    let failed_cut = draw_image(ui, entry, place);
                    let words_cut = failed_cut.is_some();
                    if let Some(words) = failed_cut {
                        self.cut_words = Some((place, words));
                    }
                    let pointed = if ready && !item.marks.is_empty() {
                        draw_marks(ui, &item.marks, [*width, *height], place)
                    } else {
                        None
                    };
                    let notes = controls.notes_on(&item.id);
                    if ready && notes.iter().any(|note| note.point.is_some()) {
                        pins = draw_pins(ui, notes, [*width, *height], place);
                    }
                    marked = pointed;
                    // Where the place cut the words of why the image cannot be shown, the pointer shows those, not its
                    // alt.
                    let alt = alt.as_deref().filter(|alt| !alt.is_empty() && !words_cut);
                    if controls.takes_click(item) {
                        // The click drawn over the image would leave its own words unhovered: those of a mark go over
                        // the click ([`Shown::draw_placed`]).
                        if ready && item.marks.iter().any(|mark| words(mark).is_some()) {
                            over_click = Some(pointed);
                        }
                        if let Some(alt) = alt {
                            response
                                .on_hover_text(egui::RichText::from(cut(alt, SHOWN_LABEL_CHARS)));
                        }
                    } else if let Some(words) = pointed.or(alt) {
                        response.on_hover_text(egui::RichText::from(cut(words, SHOWN_LABEL_CHARS)));
                    }
                }
                controls.imaged(&item.id, (place, ui.clip_rect()), [*width, *height], ready);
                image = Some(Picture {
                    place,
                    ready,
                    over_click,
                    pins,
                    marked,
                });
            }
            HeldContent::Draw { view, drawn, .. } => {
                let size = drawing_size(*view, *drawn, ui.available_width());
                let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                // In sight as an image is: at least a point of its place shows.
                let seen = place.intersect(ui.clip_rect());
                let mut ready = None;
                if ui.is_visible() && seen.width() >= 1.0 && seen.height() >= 1.0 {
                    let motion = controls.motion_of(&item.id);
                    match self.kept(&item.content, motion.as_ref(), loader) {
                        Entry::Draw(drawing) => {
                            let values = controls.moved(&item.id, drawing.motion());
                            let frame = draw::paint(ui, drawing, place, &values);
                            ready = Some((Arc::clone(drawing), frame));
                        }
                        other => {
                            if let Some(words) = draw_image(ui, other, place) {
                                self.cut_words = Some((place, words));
                            }
                        }
                    }
                }
                over = Some(Over::Drawn(Placed {
                    place,
                    view: *view,
                    ready,
                }));
            }
            HeldContent::Scene { size, .. } => {
                let size = scene_size(*size, ui.available_width());
                let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                // In sight as an image is: at least a point of its place shows.
                let seen = place.intersect(ui.clip_rect());
                if ui.is_visible() && seen.width() >= 1.0 && seen.height() >= 1.0 {
                    let hand = controls.scene(ui, item, place);
                    let view = self.draw_scene(ui, item, (place, hand.camera, hand.moves), loader);
                    if let Some(view) = view {
                        let notes = controls.notes_on(&item.id);
                        let pins = if view.picking.is_some()
                            && notes.iter().any(|note| note.at.is_some())
                        {
                            let salt = controls.salt().with(("scene-pins", item.id.as_str()));
                            draw_scene_pins(ui, notes, &view, salt)
                        } else {
                            Vec::new()
                        };
                        over = Some(Over::Scene(Viewed { view, pins }));
                    }
                    if hand.focused {
                        // The view has the keyboard, reached with Tab: a ring shows it, as a widget's focus does.
                        let stroke = ui.visuals().selection.stroke;
                        ui.painter()
                            .rect_stroke(place, 0.0, stroke, egui::StrokeKind::Inside);
                    }
                }
            }
            HeldContent::Control(control) => controls.draw(ui, item, control),
            // A sound shows its button, its label and its length (canvas #30), a synth's as the board's values stand.
            HeldContent::Sound {
                label, secs, synth, ..
            } => controls.sound(ui, item, label.as_deref(), (*secs, synth.as_deref())),
            // A feed takes the room its layout gives the item, what its title left of it.
            HeldContent::Feed { chat, .. } => {
                let left = room.map(|room| within(ui, room) - (ui.cursor().min.y - top));
                feeds::draw(ui, controls, item, *chat, left);
            }
            _ => {
                if !self.draw_live(ui, item, controls) {
                    over = draw_entry(ui, self.kept(&item.content, None, loader), item);
                }
            }
        }
        // A caption at the size of the text, in the quieter colour: the small size, 9 points, was too small to read
        // on the dark theme, in the window and in a snapshot alike.
        if let Some(caption) = &controls.caption_of(item) {
            ui.add(
                egui::Label::new(egui::RichText::new(cut(caption, SHOWN_LABEL_CHARS)).weak())
                    .wrap(),
            );
        }
        (image, over, title_line)
    }

    /// Draws the scene `item` at `place`, seen through its camera's numbers `camera` as the pass has them, its nodes as
    /// `moves` has them, none for a scene of which nothing moves (canvas #56): its stage's
    /// picture, the last one while its stage loads new models, "loading" until its stage has one, or why it cannot be
    /// shown. A context without stages, as a canvas without a renderer has, draws a plain panel that names its nodes
    /// and models. Gives back the view as it drew it, with what a click on it hits while its stage's picture of the
    /// scene drawn is there (canvas #23); none for an item that is no scene. Words of why that its place cuts are kept
    /// for the pointer over it ([`Shown::draw_whole`]).
    fn draw_scene(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        (place, camera, moves): (egui::Rect, CameraAt, Option<crate::views::Moves>),
        loader: &Loader,
    ) -> Option<View> {
        let HeldContent::Scene { nodes, models, .. } = &item.content else {
            return None;
        };
        let pixels = views::pixels_of(place.size(), ui.ctx().pixels_per_point());
        let mut view = View {
            place,
            pixels,
            pose: views::pose_of(&item.content, &camera, pixels)?,
            picking: None,
        };
        let (Some(link), Some((session, board))) = (loader.views(), &self.board) else {
            plain_scene(
                ui,
                place,
                symbios_canvas_protocol::scene::count_nodes(nodes),
                models.len(),
            );
            return Some(view);
        };
        let visuals = ui.visuals();
        let [red, green, blue, _] = visuals.faint_bg_color.to_opaque().to_array();
        let key = ViewKey {
            session: session.clone(),
            board: board.clone(),
            item: item.id.clone(),
        };
        let (showing, picking) = views::want(
            link,
            key,
            (&item.content, camera, moves),
            pixels,
            [red, green, blue],
            visuals.dark_mode,
        );
        match showing {
            Showing::Ready(texture) | Showing::Kept(texture) => {
                let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter()
                    .image(texture, place, whole, egui::Color32::WHITE);
                // What a click hits, only while the picture of what it hits is there.
                view.picking = picking;
            }
            Showing::Loading => {
                draw_image(ui, &Entry::Loading, place);
            }
            Showing::Failed(why) => {
                let failed = Entry::Failed {
                    why,
                    at: Instant::now(),
                };
                if let Some(words) = draw_image(ui, &failed, place) {
                    self.cut_words = Some((place, words));
                }
            }
        }
        Some(view)
    }

    /// Draws what the live `text` or `markdown` of `item` gives in place of its content, as the content would be
    /// drawn, up to as many characters ([`SHOWN_CHARS`]); whether it did. One that gives no value, or an item with
    /// neither, draws nothing here, and the item's own content is drawn.
    fn draw_live(&mut self, ui: &mut egui::Ui, item: &HeldItem, controls: &Controls<'_>) -> bool {
        match &item.content {
            HeldContent::Text { .. } => {
                let Some(text) = controls.content_text(item, "text") else {
                    return false;
                };
                let (shown, more) = first_chars(text.into_owned(), SHOWN_CHARS);
                // INTENTIONAL: a text has no marks' words to give back.
                let _ = draw_entry(ui, &Entry::Text { shown, more }, item);
            }
            HeldContent::Markdown { .. } => {
                let Some(text) = controls.content_text(item, "markdown") else {
                    return false;
                };
                let frame = self.frame;
                // The item's one entry, parsed again only when its text is not the one it gave last.
                let kept = self
                    .live
                    .entry((controls.salt(), item.id.clone()))
                    .or_insert_with(|| LiveDocument::of(&text, frame));
                if kept.text != *text {
                    *kept = LiveDocument::of(&text, frame);
                }
                kept.drawn = frame;
                markdown::draw(ui, &kept.blocks, SHOWN_BLOCKS);
                if kept.more > 0 {
                    ui.weak(format!(
                        "… {} more bytes; the whole document is kept",
                        kept.more
                    ));
                }
            }
            _ => return false,
        }
        true
    }

    /// What the item `item` leaves out of what it shows, as the pass `controls` are of drew it (canvas #82): of
    /// what its live `text` or `markdown` gave, which is drawn in its content's place, and else of its content as
    /// it is ready here. None for an item that shows all it has, for one whose content is not ready, and for a
    /// kind that is never cut.
    pub fn cut_of(&self, item: &HeldItem, controls: &Controls<'_>) -> Option<Cut> {
        let live = match &item.content {
            HeldContent::Text { .. } => controls
                .content_text(item, "text")
                .map(|text| text_cut(bytes_past(&text, SHOWN_CHARS))),
            HeldContent::Markdown { .. } => controls.content_text(item, "markdown").map(|_| {
                self.live
                    .get(&(controls.salt(), item.id.clone()))
                    .map_or_else(Cut::default, |kept| {
                        document_cut(kept.blocks.len(), kept.more)
                    })
            }),
            _ => None,
        };
        let cut = match live {
            Some(cut) => cut,
            None => {
                let (hash, kind) = Kind::of(&item.content)?;
                self.entries
                    .get(&(hash.to_owned(), kind, None))?
                    .entry
                    .cut()
            }
        };
        (!cut.is_none()).then_some(cut)
    }

    /// A content as the window has it, now drawn: asked for when it was not yet, or when it failed [`RETRY_AFTER`]
    /// ago or more. A control has none, and is never asked for: [`Shown::draw_item`] draws it with its values.
    fn kept(
        &mut self,
        content: &HeldContent,
        motion: Option<&Arc<Motion>>,
        loader: &Loader,
    ) -> &Entry {
        let Some((hash, kind)) = Kind::of(content) else {
            return &Entry::Loading;
        };
        let frame = self.frame;
        let kept = self
            .entries
            .entry((hash.to_owned(), kind, motion.cloned()))
            .or_insert_with(|| {
                loader.ask(hash, kind, motion);
                Kept {
                    entry: Entry::Loading,
                    bytes: 0,
                    drawn: frame,
                }
            });
        if matches!(kept.entry, Entry::Failed { at, .. } if at.elapsed() >= RETRY_AFTER) {
            loader.ask(hash, kind, motion);
            kept.entry = Entry::Loading;
            kept.bytes = 0;
        }
        kept.drawn = frame;
        &kept.entry
    }

    /// Lets go of the contents drawn longest ago, past [`KEPT_BYTES`], but never one this frame drew.
    fn trim(&mut self) {
        let frame = self.frame;
        self.live
            .retain(|_, kept| kept.drawn + LIVE_KEPT_FRAMES >= frame);
        let old = |kept: &Kept| kept.drawn < frame && !matches!(kept.entry, Entry::Loading);
        let mut held: usize = self
            .entries
            .values()
            .filter(|kept| old(kept))
            .map(|kept| kept.bytes)
            .sum();
        if held <= KEPT_BYTES {
            return;
        }
        let mut oldest: Vec<(u64, usize, Key)> = self
            .entries
            .iter()
            .filter(|(_, kept)| old(kept))
            .map(|(key, kept)| (kept.drawn, kept.bytes, key.clone()))
            .collect();
        oldest.sort_unstable_by_key(|(drawn, ..)| *drawn);
        for (_, bytes, key) in oldest {
            if held <= KEPT_BYTES {
                break;
            }
            self.entries.remove(&key);
            held -= bytes;
        }
    }
}

/// What the nodes of one board's layout are drawn with in a pass ([`Shown::draw_node`]).
struct Laying<'a, 'c, 'v> {
    /// The board's items, by id.
    items: &'a HashMap<&'a Id, &'a HeldItem>,
    loader: &'a Loader,
    /// The board's controls, which also note where each item was drawn and give the values `pages` nodes turn on.
    controls: &'c mut Controls<'v>,
    /// The height of the board's room, which a scrolling region with no height given is at most.
    window: f32,
    /// What each node's `shown` gave in the pass, by the node's address in the layout, which stays as it is through
    /// the pass ([`Laying::shows`]).
    shown: HashMap<*const Node, Guard>,
    /// The nodes fading in the pass, as [`Laying::shows`] found them: each one's opacity, and whether it fades out.
    fades: HashMap<*const Node, (f32, bool)>,
    /// The pages nodes sliding in the pass, as [`Laying::page_of`] found them: the page each slides from, and how
    /// far, eased.
    slides: HashMap<*const Node, (usize, f32)>,
    /// The page's egui context, which keeps where each transition stands from one pass to the next ([`eased`]).
    ctx: egui::Context,
}

impl Laying<'_, '_, '_> {
    /// Whether `node` is drawn in the pass, as a track of its `shown` or its live `shown` gives it
    /// ([`Controls::shows_node`]): worked out the first time the pass asks, and that answer given every time after, so
    /// that `takes_room`, a row's cells, layers and [`Shown::draw_node`] lay the node out alike, and the expression
    /// costs its work once a pass. A node fading out holds its room, and is drawn fading ([`Laying::fades`]).
    fn shows(&mut self, node: &Node) -> Guard {
        let key = std::ptr::from_ref(node);
        if let Some(guard) = self.shown.get(&key) {
            return *guard;
        }
        let eases = self.controls.node_transition(node, "shown");
        if node.live.shown.is_none() && eases.is_none() && !self.controls.tracks_node(node) {
            return Guard::Holds;
        }
        let guard = self.controls.shows_node(node);
        let path = self
            .controls
            .salt()
            .with(("node-shown", node.id.as_ref().map(Id::as_str)));
        let guard = match eased(&self.ctx, path, usize::from(guard.holds()), eases) {
            Some((_, t)) if guard.holds() => {
                self.fades.insert(key, (t, false));
                guard
            }
            Some((_, t)) => {
                self.fades.insert(key, (1.0 - t, true));
                Guard::Holds
            }
            None => guard,
        };
        self.shown.insert(key, guard);
        guard
    }

    /// The page `node`, a pages node of `count` pages turning on the value `name`, shows in the pass
    /// ([`Controls::page_number`]): worked out the first time the pass asks, as [`Laying::shows`] is, with the slide
    /// under way to it, if any ([`Laying::slides`]).
    fn page_of(&mut self, node: &Node, name: &Id, count: usize) -> usize {
        let shown = Part::shown_page(self.controls.page_number(node, name), count);
        let eases = self.controls.node_transition(node, "page");
        if let (Some(id), Some(_)) = (&node.id, eases) {
            let path = self.controls.salt().with(("page", id.as_str()));
            if let Some(slide) = eased(&self.ctx, path, shown, eases) {
                self.slides.insert(std::ptr::from_ref(node), slide);
            }
        }
        shown
    }
}

/// Where a transition stands, as the page's egui context keeps it from one pass to the next ([`eased`]): the value
/// its target gave last, and the one under way, if any: the value it eases from, when it started, and how.
#[derive(Clone, Copy)]
struct Eased {
    value: usize,
    from: Option<(usize, f64, f64, Ease)>,
    pass: u64,
}

/// Where `transition` stands at the time that comes with it, in seconds, for the target kept in `ctx` as `key`,
/// which gives `value` in this pass, a page, or 1 for shown and 0 for hidden: the value it eases from, and how far it
/// is, eased, from 0 to 1; none when none is under way, or with no transition. A change of the value starts one, when
/// the target was drawn in the pass before: whatever changed it, the person, an action, a cue or a track. One under
/// way when the value changes again ends at once, and the new one starts from the value the old one went to. While one
/// is under way, the page asks egui for the next frame ([`egui::Context::request_repaint`]).
fn eased(
    ctx: &egui::Context,
    key: egui::Id,
    value: usize,
    transition: Option<(&Transition, f64)>,
) -> Option<(usize, f32)> {
    let (transition, now) = transition?;
    let pass = ctx.cumulative_pass_nr();
    let mut kept = ctx
        .data(|data| data.get_temp::<Eased>(key))
        .unwrap_or(Eased {
            value,
            from: None,
            pass,
        });
    if kept.value != value {
        kept.from = (kept.pass + 1 >= pass).then_some((
            kept.value,
            now,
            transition.secs,
            transition.ease(),
        ));
        kept.value = value;
    }
    kept.pass = pass;
    let under_way = kept.from.and_then(|(from, started, secs, ease)| {
        let t = (now - started).max(0.0) / secs;
        (t < 1.0).then(|| (from, ease.apply(t) as f32))
    });
    if under_way.is_none() {
        kept.from = None;
    }
    ctx.data_mut(|data| data.insert_temp(key, kept));
    if under_way.is_some() {
        ctx.request_repaint();
    }
    under_way
}

/// Where the transition of `item`'s `shown` stands in the pass, as [`eased`] gives it, `guard` being what its `shown`
/// gives now: the same in one pass whoever asks, as an item is laid out and as it is drawn.
fn item_fade(
    ctx: &egui::Context,
    controls: &Controls<'_>,
    item: &HeldItem,
    guard: Guard,
) -> Option<(usize, f32)> {
    eased(
        ctx,
        controls.salt().with(("shown", item.id.as_str())),
        usize::from(guard.holds()),
        controls.item_transition(&item.id, "shown"),
    )
}

/// Whether `node` takes the height it is given in a column that has one ([`Shown::draw_shared_column`]): a `scroll`
/// node does, and a column, row, layers or pages that hold one where it takes the height given to them: anywhere in
/// a column or a row, in a node of layers that fills their place, and in the page that shows, with the values
/// `laying`'s controls show. An item takes the height its content needs, but a feed, which takes it as a scrolling
/// region does, and keeps it while it fades out ([`item_fade`]); so does a node fading out ([`Laying::fades`]).
fn takes_room(node: &Node, laying: &mut Laying<'_, '_, '_>) -> bool {
    if !laying.shows(node).holds() {
        // A node its `shown` hides draws nothing, and takes no room.
        return false;
    }
    match &node.part {
        Part::Scroll(_) => true,
        Part::Column(children) | Part::Row(children) => {
            children.iter().any(|child| takes_room(child, laying))
        }
        Part::Layers(children) => children
            .iter()
            .any(|child| child.at.is_none() && child.size.is_none() && takes_room(child, laying)),
        Part::Pages { pages, page } => {
            let shown = laying.page_of(node, page, pages.len());
            pages
                .get(shown)
                .is_some_and(|child| takes_room(child, laying))
        }
        // A feed takes it, as a scrolling region does (canvas #45), and keeps it while it fades out.
        Part::Item(id) => laying.items.get(id).is_some_and(|item| {
            matches!(item.content, HeldContent::Feed { .. }) && {
                let guard = laying.controls.shows_item(item);
                guard.holds() || item_fade(&laying.ctx, laying.controls, item, guard).is_some()
            }
        }),
    }
}

/// The factor layers drawn in a room `width` points wide narrow their nodes' `at` and `size` by
/// ([`Shown::draw_layers`]): the room's width over the width the nodes reach, the farthest of each `at`'s x plus its
/// `size`'s width, when they reach past the room, and 1 when they do not, so that layers are never enlarged. A node
/// with neither reaches nothing of its own, as it fills the place.
fn layers_scale<'n>(nodes: impl IntoIterator<Item = &'n Node>, width: f32) -> f32 {
    let reach = nodes
        .into_iter()
        .map(|node| {
            let x = node.at.map_or(0.0, |[x, _]| x);
            let w = node.size.map_or(0.0, |[w, _]| w);
            x + w
        })
        .fold(0.0, f64::max) as f32;
    if reach > width && reach.is_finite() {
        (width.max(0.0) / reach).min(1.0)
    } else {
        1.0
    }
}

/// The height a node given `room` draws in, in `ui`: `room` but for the spacing after it, never below 0.
fn within(ui: &egui::Ui, room: f32) -> f32 {
    (room - ui.spacing().item_spacing.y).max(0.0)
}

/// Each node's share of its row's width, by weight, each at most 1, as [`Shown::draw_row`] shares it among the nodes
/// it draws, for the tests. A layout read back from disk is not checked again, so a weight that is not a positive
/// number counts as none, and a row with no weight to go by, or with more than a number holds, is shared evenly.
#[cfg(test)]
fn row_shares(children: &[Node]) -> Vec<f64> {
    shares(children.iter().map(|child| child.weight).collect())
}

/// Each weight's share of their sum, as a row's nodes and a column's take them ([`Shown::draw_row`],
/// [`Shown::draw_shared_column`]): a weight that is not a positive number counts as none, and weights with nothing to
/// go by, or with more than a number holds, share evenly.
fn shares(weights: Vec<f64>) -> Vec<f64> {
    let weight = |weight: f64| {
        if weight.is_finite() && weight > 0.0 {
            weight
        } else {
            0.0
        }
    };
    let total: f64 = weights.iter().copied().map(weight).sum();
    if total.is_finite() && total > 0.0 {
        weights.iter().map(|each| weight(*each) / total).collect()
    } else {
        vec![1.0 / weights.len().max(1) as f64; weights.len()]
    }
}

/// The size, in points, that an image of `width` by `height` pixels takes on a board `room` points wide: its size as
/// the window keeps it ready, at most [`DISPLAY_SIDE`] a side, narrowed to the board, keeping its shape.
fn image_size(width: u32, height: u32, room: f32) -> egui::Vec2 {
    let size = egui::vec2(width.max(1) as f32, height.max(1) as f32);
    let size = size * (DISPLAY_SIDE as f32 / size.max_elem()).min(1.0);
    size * (room.max(0.0) / size.x).min(1.0)
}

/// The size, in points, that a drawing of the view `view`, given the size `drawn` or none, takes on a board `room`
/// points wide: its size as the window makes it ready, at most [`DISPLAY_SIDE`] a side ([`draw::drawn_size`]),
/// narrowed to the board, keeping its shape, never scaled up past it. The window and a snapshot place it so, and a
/// click and the pointer find its shapes in that place.
pub(crate) fn drawing_size(view: [f64; 4], drawn: Option<[f64; 2]>, room: f32) -> egui::Vec2 {
    let [width, height] = draw::drawn_size(view, drawn);
    let size = egui::vec2(width as f32, height as f32);
    size * (room.max(0.0) / size.x.max(f32::MIN_POSITIVE)).min(1.0)
}

/// The size, in points, that a scene given the size `size` or none takes on a board `room` points wide: its size, or
/// [`SCENE_SIZE`](symbios_canvas_protocol::scene::SCENE_SIZE), at most [`DISPLAY_SIDE`] a side, narrowed to the board,
/// keeping its shape, never scaled up past it.
pub(crate) fn scene_size(size: Option<[f64; 2]>, room: f32) -> egui::Vec2 {
    let [width, height] = size.unwrap_or(symbios_canvas_protocol::scene::SCENE_SIZE);
    let size = egui::vec2(width as f32, height as f32).max(egui::Vec2::splat(f32::MIN_POSITIVE));
    let size = size * (DISPLAY_SIDE as f32 / size.max_elem()).min(1.0);
    size * (room.max(0.0) / size.x).min(1.0)
}

/// A scene drawn where nothing renders it: a plain panel that says what it holds.
fn plain_scene(ui: &egui::Ui, place: egui::Rect, nodes: usize, models: usize) {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    ui.painter()
        .rect_filled(place, 0.0, ui.visuals().faint_bg_color);
    ui.painter().with_clip_rect(place).text(
        place.center(),
        egui::Align2::CENTER_CENTER,
        format!(
            "3D view, {}, {}",
            plural(nodes, "node", "nodes"),
            plural(models, "model", "models")
        ),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().weak_text_color(),
    );
}

/// How far a marked item's frame stands off what the item drew, in points: to its sides, into the gaps beside it, and
/// down, into the space between it and the next item; up, it stands in the space above the item's title, which
/// [`Shown::draw_item`] leaves, at half its height.
const FRAME_OFF: egui::Vec2 = egui::vec2(3.0, 2.0);

/// The radius of the ring that marks a point of an image, in points, however the image is scaled.
const RING_RADIUS: f32 = 12.0;

/// The room between a mark and the patch its words are drawn on, in points.
const WORDS_GAP: f32 = 4.0;

/// The room round a mark's words on their patch, in points.
const WORDS_PAD: f32 = 2.0;

/// How opaque the patch under a mark's words is, from 0 to 1: enough to read them on any picture, which shows through.
const WORDS_OPACITY: f32 = 0.7;

/// The most characters of a mark's words drawn beside it; the pointer over the mark shows them whole.
const MARK_WORDS_CHARS: usize = 40;

/// The fewest characters of a mark's words worth drawing: an image too narrow for them shows none, and the pointer
/// over the mark still shows them whole.
const MARK_WORDS_FEWEST: usize = 4;

/// An image as [`Shown::draw_item`] drew it.
struct Picture<'i> {
    /// Its place, as it is drawn.
    place: egui::Rect,
    /// Whether its picture was there to draw: not while it is loading, nor when it failed.
    ready: bool,
    /// For an image that takes a click and shows marks with words, the words of the mark the pointer is over, if
    /// any, which go over the click ([`Shown::draw_placed`]); none otherwise.
    over_click: Option<Option<&'i str>>,
    /// The pins of its notes, as drawn over its picture ([`draw_pins`]).
    pins: Vec<Pin>,
    /// The words of the mark the pointer is over, if any, which a pin over the mark shows after its notes'.
    marked: Option<&'i str>,
}

/// The radius of a note's pin, in points, for a number of one or two digits, however the image is scaled: a longer
/// number widens it.
const PIN_RADIUS: f32 = 8.0;

/// The room round a badge's words, in points.
const BADGE_PAD: egui::Vec2 = egui::vec2(5.0, 1.0);

/// The most notes whose words the pointer over a pin or a badge shows: the latest, and a line for the rest, which
/// the panel lists.
const HOVER_NOTES: usize = 5;

/// A pin as [`draw_pins`] or [`draw_scene_pins`] drew it: its rect, and where its notes are.
#[derive(Debug, Clone, PartialEq)]
struct Pin {
    rect: egui::Rect,
    anchor: Anchor,
}

/// Where the notes of a pin are: at a pixel of an image, or at a point of a scene, in the space of a node or in the
/// scene's own.
#[derive(Debug, Clone, PartialEq)]
enum Anchor {
    Pixel([u32; 2]),
    Scene([f64; 3], Option<Id>),
}

impl Anchor {
    /// Whether `note` is at this place.
    fn holds(&self, note: &Note) -> bool {
        match self {
            Self::Pixel(point) => note.point == Some(*point),
            Self::Scene(at, node) => note.at == Some(*at) && note.node == *node,
        }
    }

    /// The spot of `item` a click on the pin picks.
    fn spot(&self, item: &Id) -> Spot {
        let mut spot = Spot::on(Some(item.clone()));
        match self {
            Self::Pixel(point) => spot.point = Some(*point),
            Self::Scene(at, node) => {
                spot.at = Some(*at);
                spot.node.clone_from(node);
            }
        }
        spot
    }
}

/// A 3D view as the pass drew it, and the pins of its notes over it ([`draw_scene_pins`]).
struct Viewed {
    view: View,
    pins: Vec<Pin>,
}

/// Draws one pin, of the note numbered `latest`, at `centre`: a filled circle in the theme's accent colour, with a rim
/// of the darkest or lightest colour of the theme and the number in that colour, as large whatever the scale of what
/// it is over. Gives back its rect.
fn draw_pin(ui: &egui::Ui, painter: &egui::Painter, centre: egui::Pos2, latest: u64) -> egui::Rect {
    let accent = ui.visuals().selection.stroke.color;
    let rim = ui.visuals().extreme_bg_color;
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = painter.layout_no_wrap(latest.to_string(), font, rim);
    let radius = PIN_RADIUS.max(galley.size().x / 2.0 + 3.0);
    painter.circle(centre, radius, accent, egui::Stroke::new(1.5, rim));
    painter.galley(centre - galley.size() / 2.0, galley, rim);
    egui::Rect::from_center_size(centre, egui::Vec2::splat(radius * 2.0))
}

/// Draws a pin over an image drawn at `place` from its `size` in pixels for each pixel of it that `notes` are at:
/// a filled circle in the theme's accent colour, with a rim of the darkest or lightest colour of the theme and the
/// number of the latest note there in that colour, at the pixel's middle as the image is scaled, cut at the image's
/// edges, and as large whatever the scale. A note at a point past the image's pixels, as when a smaller image took
/// its place, has no pin: it shows in the item's badge ([`draw_notes`]). Gives back the pins drawn, in the order of
/// their first notes, the later drawn over the earlier.
fn draw_pins(ui: &egui::Ui, notes: &[&Note], size: [u32; 2], place: egui::Rect) -> Vec<Pin> {
    let painter = ui.painter().with_clip_rect(place);
    let mut at: Vec<([u32; 2], u64)> = Vec::new();
    for note in notes {
        let Some(point) = note.point.filter(|[x, y]| *x < size[0] && *y < size[1]) else {
            continue;
        };
        match at.iter_mut().find(|(pixel, _)| *pixel == point) {
            Some((_, latest)) => *latest = (*latest).max(note.note),
            None => at.push((point, note.note)),
        }
    }
    let pixels = [size[0].max(1) as f32, size[1].max(1) as f32];
    at.into_iter()
        .map(|(point, latest)| {
            let centre = place.min
                + egui::vec2(
                    (point[0] as f32 + 0.5) / pixels[0] * place.width(),
                    (point[1] as f32 + 0.5) / pixels[1] * place.height(),
                );
            Pin {
                rect: draw_pin(ui, &painter, centre, latest),
                anchor: Anchor::Pixel(point),
            }
        })
        .collect()
}

/// Where the pins of a view's notes were placed, kept in the context's memory under the view's own id: for the
/// camera, the picking and whether it was ready ([`Picking::ready`]), the size of the view and the points they were
/// placed for, each pin's offset from the view's top left, or none for one hidden. A view rests while nothing in it
/// moves (canvas #22), and its pins with it: a pass that draws it as the last did casts no ray.
#[derive(Clone)]
struct PinsPlaced {
    pose: Pose,
    picking: Weak<Picking>,
    ready: bool,
    size: egui::Vec2,
    anchors: Vec<Anchored>,
    shown: Vec<Option<egui::Vec2>>,
}

/// A point of a scene a note is at, and the node whose space it is in, if any.
type Anchored = ([f64; 3], Option<Id>);

/// Draws a pin over the 3D view `view` for each point of its scene that `notes` are at, as an image's pin is drawn
/// ([`draw_pin`]), at the spot of the view where the point shows through its camera, cut at the view's edges. A point
/// off the view, behind the camera, hidden by a surface in front of it by more than [`crate::picks::PIN_TOLERANCE`]
/// of its distance, or in a node the scene has no more, has no pin ([`View::pins`]); a point it shows again, as the
/// camera turns, has its pin again. No pin shows while the picking waits for the hierarchy of a large model's copy,
/// which the views keep busy for, so that the pass that finds it there places them. Where each pin goes is kept under
/// `salt` ([`PinsPlaced`]). Gives back the pins drawn, in the order of their first notes, the later drawn over the
/// earlier.
fn draw_scene_pins(ui: &egui::Ui, notes: &[&Note], view: &View, salt: egui::Id) -> Vec<Pin> {
    let Some(picking) = &view.picking else {
        return Vec::new();
    };
    let mut at: Vec<(Anchored, u64)> = Vec::new();
    for note in notes {
        let Some(point) = note.at else {
            continue;
        };
        let anchor = (point, note.node.clone());
        match at.iter_mut().find(|(seen, _)| *seen == anchor) {
            Some((_, latest)) => *latest = (*latest).max(note.note),
            None => at.push((anchor, note.note)),
        }
    }
    let anchors: Vec<Anchored> = at.iter().map(|(anchor, _)| anchor.clone()).collect();
    let size = view.place.size();
    let ready = picking.ready();
    let kept = ui
        .data(|data| data.get_temp::<PinsPlaced>(salt))
        .filter(|kept| {
            kept.pose == view.pose
                && Weak::ptr_eq(&kept.picking, &Arc::downgrade(picking))
                && kept.ready == ready
                && kept.size == size
                && kept.anchors == anchors
        });
    let shown = match kept {
        Some(kept) => kept.shown,
        None => {
            let shown: Vec<Option<egui::Vec2>> = view
                .pins(&anchors)
                .into_iter()
                .map(|pin| pin.map(|pin| pin - view.place.min))
                .collect();
            ui.data_mut(|data| {
                data.insert_temp(
                    salt,
                    PinsPlaced {
                        pose: view.pose,
                        picking: Arc::downgrade(picking),
                        ready,
                        size,
                        anchors,
                        shown: shown.clone(),
                    },
                );
            });
            shown
        }
    };
    let painter = ui.painter().with_clip_rect(view.place);
    at.into_iter()
        .zip(shown)
        .filter_map(|(((point, node), latest), shown)| {
            let centre = view.place.min + shown?;
            Some(Pin {
                rect: draw_pin(ui, &painter, centre, latest),
                anchor: Anchor::Scene(point, node),
            })
        })
        .collect()
}

/// Where an item's notes' badge goes ([`badge_of`]): by `drawn`, what the item drew, from the top of its place, the
/// box its mark frames (canvas #59), and within `place`, the item's place; beside that box only where `beside` holds,
/// which it does not for an item drawn within its clip edges, as they cut what it draws at fractions of the box; and
/// clear of the box's top right corner where `mark` holds, as the mark of the latest send of an item without a title
/// goes there (canvas #63).
#[derive(Debug, Clone, Copy)]
struct Badge {
    drawn: egui::Rect,
    place: egui::Rect,
    beside: bool,
    mark: bool,
}

/// The room a badge beside an item leaves between it and the line of a mark's frame round the item, in points.
const BADGE_CLEAR: f32 = 2.0;

/// How far a badge beside an item stands off what the item drew, in points ([`badge_of`]): clear of a mark's frame
/// round it, whose line runs [`FRAME_OFF`] off it, half its width to each side ([`frame_width`]), by [`BADGE_CLEAR`].
fn badge_gap(visuals: &egui::Visuals) -> f32 {
    FRAME_OFF.x + frame_width(visuals) / 2.0 + BADGE_CLEAR
}

/// Where the badge of `count` notes of an item goes, as `at` says, and its words, laid out: beside the top right of
/// what the item drew, clear of its mark's frame, so that it sits by the item and covers none of it, where the item's
/// place leaves the room and its clip edges do not forbid it; over that corner otherwise, as on an item that fills its
/// place, the room a mark takes left of it where the item's mark goes there ([`crate::heard::MARK_ROOM`]), whether a
/// mark shows or not, so that the badge never moves as one comes and goes; and never further left than the place
/// begins. Their count, "1 note" or "3 notes", in the room above the item's title ([`paint_badge`]), cut where the
/// item is cut.
fn badge_of(ui: &egui::Ui, at: Badge, count: usize) -> (egui::Rect, Arc<egui::Galley>) {
    let rim = ui.visuals().extreme_bg_color;
    let words = if count == 1 {
        "1 note".to_owned()
    } else {
        format!("{count} notes")
    };
    let galley =
        ui.painter()
            .layout_no_wrap(words, egui::TextStyle::Small.resolve(ui.style()), rim);
    let size = galley.size() + 2.0 * BADGE_PAD;
    let beside = at.drawn.right() + badge_gap(ui.visuals());
    let left = if at.beside && beside + size.x + 1.0 <= at.place.right() {
        beside
    } else {
        let mark = if at.mark {
            crate::heard::MARK_ROOM
        } else {
            0.0
        };
        at.drawn.right() - size.x - 1.0 - mark
    };
    let badge = egui::Rect::from_min_size(
        egui::pos2(left.max(at.place.left()), at.place.top() + 1.0),
        size,
    );
    (badge, galley)
}

/// Paints a badge at `badge` with `painter`: its words `galley` on a rounded patch of the accent colour of `visuals`,
/// with the theme's rim round it.
fn paint_badge(
    painter: &egui::Painter,
    badge: egui::Rect,
    galley: Arc<egui::Galley>,
    visuals: &egui::Visuals,
) {
    let rim = visuals.extreme_bg_color;
    painter.rect(
        badge,
        badge.height() / 2.0,
        visuals.selection.stroke.color,
        egui::Stroke::new(1.0, rim),
        egui::StrokeKind::Inside,
    );
    painter.galley(badge.min + BADGE_PAD, galley, rim);
}

/// The words the pointer over a pin or a badge shows: those of each of `notes`, with who wrote them, oldest first,
/// each cut as a mark's whole words are, the latest [`HOVER_NOTES`] of them with a line for the rest; then `mark`, the
/// words of the mark under a pin, if any.
fn notes_words(notes: &[&Note], mark: Option<&str>) -> String {
    let earlier = notes.len().saturating_sub(HOVER_NOTES);
    let mut lines = Vec::new();
    if earlier > 0 {
        lines.push(format!("{earlier} earlier, in the panel of notes"));
    }
    for note in &notes[earlier..] {
        lines.push(format!(
            "{}: {}",
            note.who(),
            cut(note.text.trim(), SHOWN_LABEL_CHARS)
        ));
    }
    if let Some(mark) = mark {
        lines.push(cut(mark, SHOWN_LABEL_CHARS).into_owned());
    }
    lines.join("\n")
}

/// Takes in the pins of the notes on `item`, and gives back the count and the words of its badge, of the notes that no
/// pin shows, for its caller to place ([`place_badges`]): those on the item as a whole, those at a point past the
/// pixels of the image it shows now, or on an item that shows no image now, and those at a point of a scene in a node
/// the scene has no more, at a point no place of the scene stands at, its numbers past what the GPU's hold or carried
/// there by its node, or on an item that shows no scene now (canvas #23). A note at a pixel of an image whose picture
/// is not there, or is out of sight, shows in neither, and its pin comes with the picture; so does a note at a point of
/// a scene, whose pin comes with the view's picture, and hides while the point does ([`draw_scene_pins`]). On a page
/// that takes input, the pointer over a pin shows its notes' words, before those of a mark there, and in the window a
/// click on one opens the panel of notes with its place picked, and runs no `do` of the item ([`Controls::pick`]); on
/// the stand-in's page, it does nothing. None when every note shows in a pin.
fn draw_notes(
    ui: &mut egui::Ui,
    item: &HeldItem,
    (image, scene): (Option<&Picture<'_>>, Option<&Viewed>),
    controls: &mut Controls<'_>,
) -> Option<(usize, String)> {
    let notes: Vec<&Note> = controls.notes_on(&item.id).to_vec();
    let pixels = match &item.content {
        HeldContent::Image { width, height, .. } => Some([*width, *height]),
        _ => None,
    };
    let within = |[x, y]: [u32; 2]| pixels.is_some_and(|[width, height]| x < width && y < height);
    // The ids of the scene's nodes, groups' and what they hold, for the notes in the space of one.
    let mut nodes: HashSet<&Id> = HashSet::new();
    let is_scene = if let HeldContent::Scene { nodes: held, .. } = &item.content {
        symbios_canvas_protocol::scene::walk_nodes(held, &mut |node| {
            nodes.extend(node.id.as_ref());
        });
        true
    } else {
        false
    };
    let in_scene = |node: Option<&Id>| is_scene && node.is_none_or(|node| nodes.contains(node));
    // A point whose numbers 32-bit floats do not hold, or that its node's place carries past them, never has a pin.
    let picking = scene.and_then(|viewed| viewed.view.picking.as_deref());
    let stands = |at: [f64; 3], node: Option<&Id>| {
        crate::picks::scene_point(at).is_finite()
            && picking.is_none_or(|picking| picking.anchor(at, node).is_some())
    };
    let badged: Vec<&Note> = notes
        .iter()
        .filter(|note| match (note.point, note.at) {
            (Some(point), _) => !within(point),
            (None, Some(at)) => !in_scene(note.node.as_ref()) || !stands(at, note.node.as_ref()),
            (None, None) => true,
        })
        .copied()
        .collect();
    let live = controls.takes_input();
    let pinned = match (image, scene) {
        (Some(picture), _) => Some((picture.pins.as_slice(), picture.place, picture.marked)),
        (None, Some(viewed)) => Some((viewed.pins.as_slice(), viewed.view.place, None)),
        (None, None) => None,
    };
    if let Some((pins, place, marked)) = pinned.filter(|_| live) {
        for (index, pin) in pins.iter().enumerate() {
            let at: Vec<&Note> = notes
                .iter()
                .filter(|note| pin.anchor.holds(note))
                .copied()
                .collect();
            let response = ui
                .interact(
                    pin.rect.intersect(place),
                    controls.salt().with(("pin", item.id.as_str(), index)),
                    // A drag too, so that a press on it reaches nothing under it, such as a slider.
                    egui::Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = if response.hovered() {
                response.on_hover_text(notes_words(&at, marked))
            } else {
                response
            };
            if response.clicked() {
                controls.pick(pin.anchor.spot(&item.id));
            }
        }
    }
    (!badged.is_empty()).then(|| (badged.len(), notes_words(&badged, None)))
}

/// The badge of an item's notes, as its item gives it to be placed ([`place_badges`]): where it goes, the count of the
/// notes it stands for and their words, its item, the clip it is cut at, its item's (canvas #62), the opacity its item
/// is drawn at as it fades, and whether it takes the pointer, as its item's controls do: a leaving item's does not.
struct LaidBadge {
    at: Badge,
    count: usize,
    words: String,
    item: Id,
    clip: egui::Rect,
    opacity: f32,
    live: bool,
}

/// The room between two badges set side by side, or one under the other, in points ([`place_badges`]).
const BADGE_SIDE: f32 = 3.0;

/// Which way a badge moves off the badges it would cover ([`place_badges`]).
#[derive(Debug, Clone, Copy)]
enum Aside {
    /// Right, away from what its item drew.
    Out,
    /// Left, over what its item drew.
    In,
    /// Down, under them.
    Down,
}

/// Where a badge at `own` goes so as to cover none of `placed`: moved `way` past each one it covers, a step for each,
/// so that it ends past them all; `own` where it covers none.
fn aside(own: egui::Rect, placed: &[egui::Rect], way: Aside) -> egui::Rect {
    let mut rect = own;
    while let Some(under) = placed.iter().find(|other| other.intersects(rect)) {
        rect = rect.translate(match way {
            Aside::Out => egui::vec2(under.right() + BADGE_SIDE - rect.left(), 0.0),
            Aside::In => egui::vec2(under.left() - BADGE_SIDE - rect.right(), 0.0),
            Aside::Down => egui::vec2(0.0, under.bottom() + BADGE_SIDE - rect.top()),
        });
    }
    rect
}

/// Draws the badges `laid`, the last given first, each where [`badge_of`] puts it. One that would cover a badge drawn
/// before it moves off it: further out, away from what its item drew, for a badge beside its item; further in; or
/// under it; the first of these that stays in its item's place and in sight whole, and where none does, it stays
/// where it would be, over the other. So the badges of layers that share a corner stand side by side, the uppermost
/// layer's where its own would be (canvas #62). One its item's edges cut away whole where it would be shows nothing,
/// and leaves its spot to the next. Each is cut at its clip and drawn at its item's opacity, and, on a page that takes
/// input and for an item that is not leaving, the pointer over one shows its notes' words, and in the window a click
/// on one opens the panel of notes with its item picked, and runs no `do` of the item ([`Controls::pick`]); on the
/// stand-in's page, it does nothing.
fn place_badges(ui: &mut egui::Ui, laid: Vec<LaidBadge>, controls: &mut Controls<'_>) {
    let mut placed: Vec<egui::Rect> = Vec::new();
    for badge in laid.into_iter().rev() {
        let (own, galley) = badge_of(ui, badge.at, badge.count);
        if !own.intersect(badge.clip).is_positive() {
            continue;
        }
        let rect = if placed.iter().any(|other| other.intersects(own)) {
            let beside = own.left() > badge.at.drawn.right();
            [
                beside.then_some(Aside::Out),
                Some(Aside::In),
                Some(Aside::Down),
            ]
            .into_iter()
            .flatten()
            .map(|way| aside(own, &placed, way))
            .find(|rect| badge.at.place.contains_rect(*rect) && badge.clip.contains_rect(*rect))
            .unwrap_or(own)
        } else {
            own
        };
        placed.push(rect);
        let mut painter = ui.painter().with_clip_rect(badge.clip);
        painter.set_opacity(badge.opacity);
        paint_badge(&painter, rect, galley, ui.visuals());
        if !(badge.live && controls.takes_input()) {
            continue;
        }
        let response = ui
            .interact(
                rect.intersect(badge.clip),
                controls.salt().with(("badge", badge.item.as_str())),
                // A drag too: egui gives a drag past a widget that only clicks to the one under it, and a slider
                // under the badge would take its value from the press.
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let response = if response.hovered() {
            response.on_hover_text(badge.words)
        } else {
            response
        };
        if response.clicked() {
            controls.pick(Spot::on(Some(badge.item)));
        }
    }
}

/// Whether the title of `item` keeps room before its first line for the mark of the item's latest send
/// ([`crate::heard::MARK_ROOM`]): that of an item that is no control but sends, by its `do`, by its links or by the
/// `do` of a node of its scene (canvas #56); a control's mark goes on its control. It keeps it on every page, a
/// snapshot's too, so that a title starts and wraps where the window has it.
fn keeps_mark_room(item: &HeldItem) -> bool {
    !matches!(item.content, HeldContent::Control(_))
        && (!item.actions.is_empty() || !item.links.is_empty() || crate::controls::node_does(item))
}

/// Frames what a marked item drew, `rect`, from the top of its place, so that the person sees which one is meant
/// (canvas #59): a line twice as thick as egui's selection stroke, in its colour, the theme's accent, round it and off
/// it ([`FRAME_OFF`]), so that it hides nothing of the item, and nothing moves as the mark comes and goes. It is cut
/// where the item is cut, but for the frame's own room to each side, which a row's gaps leave.
fn draw_frame(ui: &egui::Ui, rect: egui::Rect) {
    let stroke = egui::Stroke::new(
        frame_width(ui.visuals()),
        ui.visuals().selection.stroke.color,
    );
    let frame = egui::Rect::from_min_max(
        egui::pos2(rect.left() - FRAME_OFF.x, rect.top() + 4.0),
        rect.max + FRAME_OFF,
    );
    let clip = ui.clip_rect();
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(egui::Rect::from_x_y_ranges(
        clip.x_range().expand(FRAME_OFF.x + stroke.width),
        clip.y_range(),
    ));
    painter.rect_stroke(
        frame,
        ui.visuals().widgets.noninteractive.corner_radius,
        stroke,
        egui::StrokeKind::Middle,
    );
}

/// The width of the line of a marked item's frame ([`draw_frame`]), in points: twice egui's selection stroke.
fn frame_width(visuals: &egui::Visuals) -> f32 {
    visuals.selection.stroke.width.max(1.0) * 2.0
}

/// Draws an image's marks over it, as it is drawn at `place` from its `size` in pixels, and gives back the words of the
/// mark the pointer is over, the last drawn of those it is over that has words: each region a rectangle, or a ring of
/// [`RING_RADIUS`] round its point, in the theme's accent colour over a rim of the darkest or lightest colour of the
/// theme, so that it shows on any picture, with its words beside it ([`draw_words`]); all of it cut at the image's
/// edges ([`Mark`]). The pointer is over a mark within its line: inside a rectangle, or inside a ring.
fn draw_marks<'m>(
    ui: &egui::Ui,
    marks: &'m [Mark],
    size: [u32; 2],
    place: egui::Rect,
) -> Option<&'m str> {
    let painter = ui.painter().with_clip_rect(place);
    let accent = ui.visuals().selection.stroke.color;
    let rim = ui.visuals().extreme_bg_color;
    let (line, under) = (egui::Stroke::new(2.0, accent), egui::Stroke::new(4.0, rim));
    let font = egui::TextStyle::Body.resolve(ui.style());
    let pixels = [f64::from(size[0].max(1)), f64::from(size[1].max(1))];
    // Where the pointer is, when it is over the part of the image in sight and nothing of another layer covers it.
    let pointer = if ui.rect_contains_pointer(place) {
        ui.input(|input| input.pointer.hover_pos())
    } else {
        None
    };
    let mut pointed = None;
    // A spot of the image in its pixels, as a spot of the place, cut to the image first, so that a region far past
    // its edge comes to no spot past the place's.
    let spot = |x: f64, y: f64| {
        let along = |at: f64, of: usize| (at.clamp(0.0, pixels[of]) / pixels[of]) as f32;
        egui::pos2(
            place.left() + along(x, 0) * place.width(),
            place.top() + along(y, 1) * place.height(),
        )
    };
    for mark in marks {
        let [x, y] = mark.at;
        let (drawn, over) = match mark.size {
            Some([width, height]) => {
                if x >= pixels[0] || y >= pixels[1] {
                    continue;
                }
                let region = egui::Rect::from_min_max(spot(x, y), spot(x + width, y + height));
                for stroke in [under, line] {
                    painter.rect_stroke(region, 0.0, stroke, egui::StrokeKind::Middle);
                }
                let over = pointer.is_some_and(|at| region.expand(under.width / 2.0).contains(at));
                (region, over)
            }
            None => {
                let centre = place.min
                    + egui::vec2(
                        (x / pixels[0]) as f32 * place.width(),
                        (y / pixels[1]) as f32 * place.height(),
                    );
                // A ring wholly past the image's edge shows nothing; the clip cuts the rest of one at its edge.
                if !place.expand(RING_RADIUS).contains(centre) {
                    continue;
                }
                for stroke in [under, line] {
                    painter.circle_stroke(centre, RING_RADIUS, stroke);
                }
                let over = pointer
                    .is_some_and(|at| at.distance(centre) <= RING_RADIUS + under.width / 2.0);
                let ring =
                    egui::Rect::from_center_size(centre, egui::Vec2::splat(RING_RADIUS * 2.0));
                (ring, over)
            }
        };
        if let Some(label) = words(mark) {
            if over {
                pointed = Some(label);
            }
            draw_words(
                &painter,
                label,
                (drawn, mark.size.is_none()),
                place,
                (font.clone(), accent, rim),
            );
        }
    }
    pointed
}

/// The words of `mark`, when it has any.
fn words(mark: &Mark) -> Option<&str> {
    mark.label.as_deref().filter(|label| !label.is_empty())
}

/// Draws the words `label` of a mark drawn at `drawn`, a ring's or a rectangle's, beside it and never on it
/// ([`beside`]), with `painter`, which cuts them at the image's edges: on one line, cut with "…" to the shorter of
/// [`MARK_WORDS_CHARS`] characters and what fits the width of `place`, the image as it is drawn, in `font` and the
/// accent colour, on a patch of the rim's colour through which the picture shows ([`WORDS_OPACITY`]). Words cut to
/// fewer than [`MARK_WORDS_FEWEST`] characters are not drawn.
fn draw_words(
    painter: &egui::Painter,
    label: &str,
    (drawn, ring): (egui::Rect, bool),
    place: egui::Rect,
    (font, accent, rim): (egui::FontId, egui::Color32, egui::Color32),
) {
    let room = place.width() - 2.0 * WORDS_PAD;
    if room <= 0.0 {
        return;
    }
    // One line: a line end or a tab in the words is a space.
    let line: String = cut(label, MARK_WORDS_CHARS)
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let mut job =
        egui::text::LayoutJob::single_section(line, egui::TextFormat::simple(font, accent));
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = painter.layout_job(job);
    // What is cut to the width ends in egui's "…", in place of the characters that do not fit.
    let shown = galley
        .rows
        .first()
        .map_or(0, |row| row.row.glyphs.len())
        .saturating_sub(usize::from(galley.elided));
    if galley.elided && shown < MARK_WORDS_FEWEST {
        return;
    }
    let patch = galley.size() + egui::Vec2::splat(2.0 * WORDS_PAD);
    let at = beside(drawn, patch, place, ring);
    painter.rect_filled(
        egui::Rect::from_min_size(at, patch),
        2.0,
        rim.gamma_multiply(WORDS_OPACITY),
    );
    painter.galley(at + egui::Vec2::splat(WORDS_PAD), galley, accent);
}

/// Where the patch of a mark's words goes, `size` large, beside the mark drawn at `drawn` and never on it: a
/// rectangle's below it, or above it when there is no room below in `place`, the image as it is drawn; a ring's to its
/// right, or to its left when there is no room to the right. With room on neither side, it goes on the side with more,
/// where the image's edge cuts it. Along the side it keeps inside the image, where it fits.
fn beside(drawn: egui::Rect, size: egui::Vec2, place: egui::Rect, ring: bool) -> egui::Pos2 {
    // The near side when it has room, else the far side when that has, else the side with more room.
    let side = |near: f32, far: f32, room_near: f32, room_far: f32, length: f32| {
        if room_near >= length {
            near
        } else if room_far >= length || room_far > room_near {
            far
        } else {
            near
        }
    };
    // Inside the image along the side, where it fits; from the image's start where it does not.
    let along = |start: f32, low: f32, high: f32, length: f32| start.min(high - length).max(low);
    if ring {
        let x = side(
            drawn.right() + WORDS_GAP,
            drawn.left() - WORDS_GAP - size.x,
            place.right() - drawn.right() - WORDS_GAP,
            drawn.left() - WORDS_GAP - place.left(),
            size.x,
        );
        let y = along(
            drawn.center().y - size.y / 2.0,
            place.top(),
            place.bottom(),
            size.y,
        );
        egui::pos2(x, y)
    } else {
        let y = side(
            drawn.bottom() + WORDS_GAP,
            drawn.top() - WORDS_GAP - size.y,
            place.bottom() - drawn.bottom() - WORDS_GAP,
            drawn.top() - WORDS_GAP - place.top(),
            size.y,
        );
        let x = along(drawn.left(), place.left(), place.right(), size.x);
        egui::pos2(x, y)
    }
}

/// Draws an image's content in its place: the picture once it is ready, and until then a plain patch of its size
/// that says it is loading. One that cannot be shown says why on the patch, from its top left, wrapped to its width
/// and cut at its edges, so that the words sit where the content would, and nothing below moves; gives back the words
/// whole when the patch cut them, for the pointer over it to show ([`Shown::draw_whole`]).
fn draw_image(ui: &mut egui::Ui, entry: &Entry, place: egui::Rect) -> Option<String> {
    match entry {
        Entry::Image(texture) => egui::Image::from_texture(texture).paint_at(ui, place),
        Entry::Loading => {
            ui.painter()
                .rect_filled(place, 0.0, ui.visuals().faint_bg_color);
            ui.painter().with_clip_rect(place).text(
                place.left_top() + egui::vec2(4.0, 2.0),
                egui::Align2::LEFT_TOP,
                "loading…",
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().weak_text_color(),
            );
        }
        Entry::Failed { why, .. } => {
            ui.painter()
                .rect_filled(place, 0.0, ui.visuals().faint_bg_color);
            let words = format!("this content cannot be shown: {why}");
            let room = place.shrink2(FAILED_PAD);
            let colour = ui.visuals().error_fg_color;
            let galley = ui.painter().layout(
                words.clone(),
                egui::TextStyle::Body.resolve(ui.style()),
                colour,
                room.width().max(0.0),
            );
            let size = galley.size();
            ui.painter()
                .with_clip_rect(place.intersect(ui.clip_rect()))
                .galley(room.min, galley, colour);
            if size.x > room.width() + 0.5 || size.y > room.height() + 0.5 {
                return Some(words);
            }
        }
        // A content asked for as an image is made ready as nothing else.
        Entry::Text { .. }
        | Entry::Markdown { .. }
        | Entry::Table(_)
        | Entry::Styled(_)
        | Entry::Code(_)
        | Entry::Draw(_) => {}
    }
    None
}

/// The room between the patch of a content that cannot be shown and the words that say why, in points: as much as a
/// loading patch leaves before its word.
const FAILED_PAD: egui::Vec2 = egui::vec2(4.0, 2.0);

/// What goes over an item's content once it is drawn, as [`draw_entry`] gives it back.
enum Over {
    /// The line of a code view the pointer is over, where it shows, with the words of the marks that go after it.
    Words(egui::Rect, String),
    /// Where a styled text drew the words of its links.
    Links(styled::Linked),
    /// A drawing as the pass drew it, which a click and the pointer look at.
    Drawn(Placed),
    /// A 3D view as the pass drew it, which a click looks at, and its notes' pins.
    Scene(Viewed),
}

/// Draws the content of an item that is not an image ([`draw_image`]) as the window has it. Gives back, for a code
/// view, the line the pointer is over where it shows, with the words of the marks that go after it, when it has any;
/// and for a styled text whose spans name links, where it drew them.
fn draw_entry(ui: &mut egui::Ui, entry: &Entry, item: &HeldItem) -> Option<Over> {
    match entry {
        Entry::Loading => {
            ui.weak("loading…");
        }
        Entry::Failed { why, .. } => {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("this content cannot be shown: {why}"),
            );
        }
        Entry::Text { shown, more } => {
            ui.add(egui::Label::new(egui::RichText::new(shown).monospace()).wrap());
            if *more > 0 {
                ui.weak(format!("… {more} more bytes; the whole text is kept"));
            }
        }
        Entry::Markdown { blocks, more } => {
            markdown::draw(ui, blocks, SHOWN_BLOCKS);
            if *more > 0 {
                ui.weak(format!("… {more} more bytes; the whole document is kept"));
            }
        }
        Entry::Table(table) => draw_table(ui, table, item.id.as_str()),
        Entry::Styled(styled) => return styled::draw_styled(ui, styled).map(Over::Links),
        Entry::Code(code) => {
            return styled::draw_code(ui, code, item.id.as_str())
                .map(|(line, words)| Over::Words(line, words));
        }
        // Only an image is made ready as one, and a drawing, and each draws in its place.
        Entry::Image(_) | Entry::Draw(_) => {}
    }
    None
}

/// Draws a table: its columns' names, then its rows as the item shows them, striped, in a grid that scrolls sideways
/// when it is wider than the board. `salt`, the item's id, keeps two tables on one board apart.
fn draw_table(ui: &mut egui::Ui, table: &ShownTable, salt: &str) {
    egui::ScrollArea::horizontal()
        .id_salt(("table-scroll", salt))
        .show(ui, |ui| {
            egui::Grid::new(("table", salt))
                .striped(true)
                .num_columns(table.columns.len())
                .show(ui, |ui| {
                    for column in &table.columns {
                        ui.strong(column);
                    }
                    ui.end_row();
                    for row in &table.rows {
                        for cell in row {
                            ui.label(cell);
                        }
                        ui.end_row();
                    }
                });
        });
    if table.more > 0 {
        ui.weak(format!(
            "… {} more rows; the whole table is kept",
            table.more
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::tests::TestDir;
    use crate::items::tests::png;
    use symbios_canvas_protocol::{Id, MAX_STORE_BYTES, State};

    fn held(
        store: &Store,
        id: &str,
        content: impl FnOnce(String, u64) -> HeldContent,
        bytes: &[u8],
    ) -> HeldItem {
        HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new(id).unwrap(),
            title: Some(format!("The {id}")),
            caption: Some("a caption".into()),
            content: content(store.put(bytes).unwrap().into(), bytes.len() as u64),
        }
    }

    /// Draws `items` until every content is ready, and gives back what the window keeps.
    fn draw_until_ready(store: Store, items: &[HeldItem]) -> Shown {
        let (wake, wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        // No renderer takes the frames' textures; egui wants that said.
        ctx.run_ui(egui::RawInput::default(), |ui| {
            shown.draw(
                ui,
                items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            )
        })
        .textures_delta
        .clear();
        let asked = shown.entries.len();
        for _ in 0..asked {
            wakes
                .recv_timeout(Duration::from_secs(10))
                .expect("the loaders wake the loop as each content is ready");
        }
        ctx.run_ui(egui::RawInput::default(), |ui| {
            shown.take_ready(&loader, ui.ctx());
            shown.draw(
                ui,
                items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            );
        })
        .textures_delta
        .clear();
        shown
    }

    #[test]
    fn each_kind_is_made_ready_from_the_store_and_a_large_image_scaled_down() {
        let dir = TestDir::new("shown-ready");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = store.put(b"the plan").unwrap().to_string();
        let big = store.put(&png(DISPLAY_SIDE * 2, 10)).unwrap().to_string();
        let table = store
            .put(br#"{"columns":["a"],"rows":[[1],[null]]}"#)
            .unwrap()
            .to_string();
        let markdown = store.put(b"# Two ways").unwrap().to_string();

        let Ok(Ready::Text {
            shown: read,
            more: 0,
        }) = make_ready(&store, &text, Kind::Text, None)
        else {
            panic!("the text was not made ready");
        };
        let Ok(Ready::Image(image)) = make_ready(&store, &big, Kind::Image, None) else {
            panic!("the image was not made ready");
        };
        let Ok(Ready::Table(read_table)) = make_ready(&store, &table, Kind::Table, None) else {
            panic!("the table was not made ready");
        };
        let Ok(Ready::Markdown { blocks, more: 0 }) =
            make_ready(&store, &markdown, Kind::Markdown, None)
        else {
            panic!("the markdown was not made ready");
        };

        assert_eq!(read, "the plan");
        assert_eq!(image.size, [DISPLAY_SIDE as usize, 5]);
        assert_eq!(read_table.rows, [vec!["1".to_owned()], vec![String::new()]]);
        assert_eq!(blocks.len(), 1);
        assert!(
            make_ready(&store, &text, Kind::Image, None).is_err(),
            "a text is no image"
        );
        assert!(make_ready(&store, "0123456789abcdef0123456789abcdef", Kind::Text, None).is_err());
    }

    #[test]
    fn what_an_item_leaves_out_is_said_alike_as_it_is_put_and_as_a_pass_drew_it() {
        let dir = TestDir::new("shown-cut");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let table = |id: &str, columns: usize, rows: usize| {
            let names: Vec<String> = (0..columns).map(|column| format!("c{column}")).collect();
            let stored: StoredTable = StoredTable {
                columns: names.clone(),
                rows: vec![vec![Cell::Bool(true); columns]; rows],
            };
            held(
                &store,
                id,
                |hash, size| HeldContent::Table {
                    hash,
                    size,
                    columns: names,
                    rows: rows as u64,
                },
                &serde_json::to_vec(&stored).unwrap(),
            )
        };
        let text = |id: &str, text: &str| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                text.as_bytes(),
            )
        };
        let document = |id: &str, text: &str| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Markdown { hash, size },
                text.as_bytes(),
            )
        };
        let spans =
            serde_json::json!({"spans": [{"text": "a"}, {"text": "y".repeat(SHOWN_CHARS + 6)}]});
        let items = [
            text("small", "the plan"),
            // Two bytes a character: the characters shown are counted, and what follows them in bytes.
            text("long", &"é".repeat(SHOWN_CHARS + 10)),
            document("list", &"- a\n".repeat(SHOWN_BLOCKS + 5)),
            // Long enough to be looked at, with too few blocks to be cut.
            document("essay", &"word ".repeat(SHOWN_BLOCKS)),
            table("fits", 3, SHOWN_ROWS),
            table("tall", 3, SHOWN_ROWS + 100),
            table("wide", 10, 300),
            held(
                &store,
                "styled",
                |hash, size| HeldContent::Styled {
                    hash,
                    size,
                    spans: 2,
                    links: Vec::new(),
                },
                &serde_json::to_vec(&spans).unwrap(),
            ),
        ];

        let put: Vec<(&str, bool, Cut)> = items
            .iter()
            .map(|item| {
                (
                    item.id.as_str(),
                    may_cut(&item.content),
                    cut_put(&store, &item.content),
                )
            })
            .collect();
        let shown = draw_until_ready(store.clone(), &items);
        let values = State::new();
        let controls = Controls::still(&values);

        let chars = |more: u64| Cut {
            chars: Some(SHOWN_CHARS as u64),
            more_bytes: Some(more),
            ..Cut::default()
        };
        let rows = |shown: u64, all: u64| Cut {
            rows: Some([shown, all]),
            ..Cut::default()
        };
        assert_eq!(
            put,
            [
                ("small", false, Cut::default()),
                ("long", true, chars(20)),
                (
                    "list",
                    true,
                    Cut {
                        blocks: Some([SHOWN_BLOCKS as u64, SHOWN_BLOCKS as u64 + 5]),
                        ..Cut::default()
                    }
                ),
                ("essay", true, Cut::default()),
                ("fits", false, Cut::default()),
                ("tall", true, rows(500, 600)),
                ("wide", true, rows(199, 300)),
                ("styled", true, chars(7)),
            ]
        );
        for (item, (id, _, put)) in items.iter().zip(&put) {
            assert_eq!(
                shown.cut_of(item, &controls),
                (!put.is_none()).then(|| put.clone()),
                "{id}: a pass that drew it says what its put said"
            );
        }
        // A content the store lacks says nothing as it is put: the board says why once it draws it.
        let lacking = HeldContent::Text {
            hash: "0123456789abcdef0123456789abcdef".into(),
            size: SHOWN_CHARS as u64 * 2,
        };
        assert!(may_cut(&lacking) && cut_put(&store, &lacking).is_none());
    }

    #[test]
    fn what_a_live_document_leaves_out_is_said_of_what_it_gave_and_not_of_the_items_content() {
        let dir = TestDir::new("shown-cut-live");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let doc = item(serde_json::json!({
            "id": "doc",
            "content": {"kind": "markdown", "hash": "00000000000000000000000000000000", "size": 3},
            "live": {"markdown": {"value": "notes"}},
        }));
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let mut cut_with = |notes: &str| {
            let values: State =
                serde_json::from_value(serde_json::json!({ "notes": notes })).unwrap();
            let mut cut = None;
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut controls = Controls::still(&values);
                shown.draw(ui, std::slice::from_ref(&doc), None, &loader, &mut controls);
                cut = shown.cut_of(&doc, &controls);
            })
            .textures_delta
            .clear();
            cut
        };

        let long = cut_with(&"- a\n".repeat(SHOWN_BLOCKS + 3));
        let short = cut_with("# Notes");

        assert_eq!(
            long,
            Some(Cut {
                blocks: Some([SHOWN_BLOCKS as u64, SHOWN_BLOCKS as u64 + 3]),
                ..Cut::default()
            })
        );
        assert_eq!(short, None);
    }

    #[test]
    fn what_an_item_shows_is_capped_as_its_content_is_made_ready() {
        let dir = TestDir::new("shown-caps");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // Two bytes a character, so that the cut is counted in characters and the rest in bytes.
        let long = "é".repeat(SHOWN_CHARS + 10);
        let text = store.put(long.as_bytes()).unwrap().to_string();
        let document = store
            .put(format!("# Notes\n\n```\n{}\n```", "x".repeat(SHOWN_CHARS * 3)).as_bytes())
            .unwrap()
            .to_string();
        let wide: StoredTable = StoredTable {
            columns: (0..1_000).map(|column| format!("c{column}")).collect(),
            rows: (0..3)
                .map(|_| (0..1_000).map(|_| Cell::Text("y".repeat(1_000))).collect())
                .collect(),
        };
        let table = store
            .put(&serde_json::to_vec(&wide).unwrap())
            .unwrap()
            .to_string();

        let Ok(Ready::Text { shown, more }) = make_ready(&store, &text, Kind::Text, None) else {
            panic!("the text was not made ready");
        };
        let Ok(Ready::Markdown {
            blocks,
            more: more_bytes,
        }) = make_ready(&store, &document, Kind::Markdown, None)
        else {
            panic!("the document was not made ready");
        };
        let Ok(Ready::Table(table)) = make_ready(&store, &table, Kind::Table, None) else {
            panic!("the table was not made ready");
        };

        assert_eq!((shown.chars().count(), more), (SHOWN_CHARS, 20));
        let Block::Code(code) = &blocks[1] else {
            panic!("{:?}", blocks[1]);
        };
        assert!(
            code.len() < SHOWN_CHARS,
            "one block holds no more than the cap"
        );
        assert!(more_bytes > SHOWN_CHARS, "{more_bytes}");
        assert_eq!(
            (table.columns.len(), table.rows.len(), table.more),
            (1_000, 1, 2)
        );
        assert_eq!(
            table.rows[0][0].chars().count(),
            SHOWN_CELL_CHARS + 1,
            "cut, with its mark"
        );
        assert!(table.rows[0][0].ends_with('…'));
        assert_eq!(cut("short", 10), "short");
        assert_eq!(cut("a long title", 6), "a long…");
    }

    #[test]
    fn a_board_draws_loading_until_its_contents_are_ready_and_then_draws_them() {
        let dir = TestDir::new("shown-draw");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items = [
            held(
                &store,
                "note",
                |hash, size| HeldContent::Text { hash, size },
                b"the plan",
            ),
            held(
                &store,
                "doc",
                |hash, size| HeldContent::Markdown { hash, size },
                b"# H\n\n- a\n- b",
            ),
            held(
                &store,
                "figure",
                |hash, size| HeldContent::Image {
                    hash,
                    format: symbios_canvas_protocol::ImageFormat::Png,
                    size,
                    width: 4,
                    height: 3,
                    alt: Some("a red patch".into()),
                },
                &png(4, 3),
            ),
            held(
                &store,
                "times",
                |hash, size| HeldContent::Table {
                    hash,
                    size,
                    columns: vec!["build".into(), "seconds".into()],
                    rows: 1,
                },
                br#"{"columns":["build","seconds"],"rows":[["0.26.2",41]]}"#,
            ),
        ];
        let (wake, wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();

        // No renderer takes the frames' textures; egui wants that said.
        ctx.run_ui(egui::RawInput::default(), |ui| {
            shown.draw(
                ui,
                &items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            )
        })
        .textures_delta
        .clear();
        let loading = shown
            .entries
            .values()
            .filter(|kept| matches!(kept.entry, Entry::Loading))
            .count();
        for _ in &items {
            wakes
                .recv_timeout(Duration::from_secs(10))
                .expect("the loaders wake the loop as each content is ready");
        }
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            shown.take_ready(&loader, ui.ctx());
            shown.draw(
                ui,
                &items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            );
        });
        let textures = output.textures_delta.set.len();
        output.textures_delta.clear();

        assert_eq!(
            loading, 4,
            "every content was asked for once, in the first frame"
        );
        let failed: Vec<&String> = shown
            .entries
            .values()
            .filter_map(|kept| match &kept.entry {
                Entry::Failed { why, .. } => Some(why),
                _ => None,
            })
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
        assert!(
            shown
                .entries
                .values()
                .all(|kept| !matches!(kept.entry, Entry::Loading)),
            "every content is ready"
        );
        assert!(!output.shapes.is_empty());
        assert!(textures >= 1, "the image's texture went to the renderer");
        let images = shown
            .entries
            .values()
            .filter(|kept| matches!(kept.entry, Entry::Image(_)))
            .count();
        assert_eq!(images, 1, "the image became a texture");
    }

    #[test]
    fn only_the_images_in_sight_are_asked_for() {
        let dir = TestDir::new("shown-sight");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items: Vec<HeldItem> = (0..30)
            .map(|number| {
                let height = 300 + number;
                held(
                    &store,
                    &format!("figure-{number}"),
                    |hash, size| HeldContent::Image {
                        hash,
                        format: symbios_canvas_protocol::ImageFormat::Png,
                        size,
                        width: 400,
                        height,
                        alt: None,
                    },
                    &png(400, height),
                )
            })
            .collect();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let screen = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };

        // No renderer takes the frames' textures; egui wants that said.
        ctx.run_ui(screen, |ui| {
            shown.draw(
                ui,
                &items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            )
        })
        .textures_delta
        .clear();

        let asked: Vec<usize> = (0..items.len())
            .filter(|&number| {
                let (hash, kind) = Kind::of(&items[number].content).unwrap();
                shown.entries.contains_key(&(hash.to_owned(), kind, None))
            })
            .collect();
        assert!(!asked.is_empty() && asked.len() < 5, "{asked:?}");
        assert_eq!(
            asked,
            (0..asked.len()).collect::<Vec<_>>(),
            "the first ones, at the top"
        );
        assert_eq!(image_size(4096, 1024, 800.0), egui::vec2(800.0, 200.0));
        assert_eq!(image_size(400, 300, 800.0), egui::vec2(400.0, 300.0));
        // A drawing is held to the same side, keeping its shape, then narrowed to the board.
        let huge = [0.0, 0.0, 1_000_000.0, 250_000.0];
        assert_eq!(drawing_size(huge, None, 4000.0), egui::vec2(2048.0, 512.0));
        assert_eq!(drawing_size(huge, None, 1024.0), egui::vec2(1024.0, 256.0));
        assert_eq!(
            drawing_size([0.0, 0.0, 1.0, 1.0], Some([512.0, 4096.0]), 4000.0),
            egui::vec2(256.0, 2048.0)
        );
        assert_eq!(
            drawing_size([0.0, 0.0, 100.0, 130.0], Some([200.0, 260.0]), 800.0),
            egui::vec2(200.0, 260.0)
        );
    }

    #[test]
    fn a_narrow_cell_leaves_the_next_in_place_and_an_image_that_shows_no_point_is_not_asked_for() {
        let dir = TestDir::new("shown-cells");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items = [
            held(
                &store,
                "times",
                |hash, size| HeldContent::Table {
                    hash,
                    size,
                    columns: vec!["build".into(), "seconds".into()],
                    rows: 1,
                },
                br#"{"columns":["build","seconds"],"rows":[["0.26.2",41]]}"#,
            ),
            held(
                &store,
                "note",
                |hash, size| HeldContent::Text { hash, size },
                b"the plan",
            ),
            held(
                &store,
                "tiny",
                |hash, size| HeldContent::Image {
                    hash,
                    format: symbios_canvas_protocol::ImageFormat::Png,
                    size,
                    width: 4,
                    height: 3,
                    alt: None,
                },
                &png(4, 3),
            ),
            HeldItem {
                title: None,
                ..held(
                    &store,
                    "dot",
                    |hash, size| HeldContent::Image {
                        hash,
                        format: symbios_canvas_protocol::ImageFormat::Png,
                        size,
                        width: 2,
                        height: 2,
                        alt: None,
                    },
                    &png(2, 2),
                )
            },
        ];
        // The table's cell is narrower than the least width egui gives a table's scroll area. The images' cells have
        // no width: the first image's title overflows its cell and so gives the image a size, while the second, with
        // no title, has a place of no size.
        let layout: Node = serde_json::from_value(serde_json::json!({"row": [
            {"item": "times"},
            {"item": "note", "weight": 20},
            {"item": "tiny", "weight": 1e-300},
            {"item": "dot", "weight": 1e-300}
        ]}))
        .unwrap();
        let (wake, wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let screen = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };

        // No renderer takes the frames' textures; egui wants that said.
        ctx.run_ui(screen(), |ui| {
            shown.draw(
                ui,
                &items,
                Some(&layout),
                &loader,
                &mut Controls::still(&State::new()),
            )
        })
        .textures_delta
        .clear();
        let asked = shown.entries.len();
        for _ in 0..asked {
            wakes
                .recv_timeout(Duration::from_secs(10))
                .expect("the loaders wake the loop as each content is ready");
        }
        let mut output = ctx.run_ui(screen(), |ui| {
            shown.take_ready(&loader, ui.ctx());
            shown.draw(
                ui,
                &items,
                Some(&layout),
                &loader,
                &mut Controls::still(&State::new()),
            );
        });
        output.textures_delta.clear();

        assert_eq!(
            asked, 2,
            "the table and the text, not the images that show no point"
        );
        assert!(
            shown
                .entries
                .values()
                .any(|kept| matches!(kept.entry, Entry::Table(_))),
            "the table is ready and drawn"
        );
        let note = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "The note" => Some(text.pos),
                _ => None,
            })
            .expect("the note's title is drawn");
        let gap = ctx.global_style().spacing.item_spacing.x;
        let gaps = 3.0 * gap;
        let first_cell = (800.0 - gaps) / 21.0;
        assert!(
            (note.x - (first_cell + gap)).abs() < 1.0,
            "the note's cell starts where its share puts it: {note:?}"
        );
    }

    #[test]
    fn a_scene_where_no_stage_renders_is_a_plain_panel_and_where_one_does_it_is_asked_of_the_stage()
    {
        let dir = TestDir::new("shown-scene");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = symbios_canvas_protocol::ContentHash::of(b"model").to_string();
        let node: symbios_canvas_protocol::SceneNode =
            serde_json::from_value(serde_json::json!({"model": hash})).unwrap();
        let facts = symbios_canvas_protocol::ModelFacts {
            format: symbios_canvas_protocol::ModelFormat::Glb,
            size: 1,
            scene: 0,
            triangles: 12,
            entities: 2,
            images: 0,
            pixels: 0,
            decoded: 0,
            animations: 0,
            animation_names: Vec::new(),
            suns: 0,
            point_lights: 0,
            spot_lights: 0,
            bounds: [[-0.5; 3], [0.5; 3]],
        };
        let items = [HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new("view").unwrap(),
            title: None,
            caption: None,
            content: HeldContent::Scene {
                // A model, and a group that holds it again: three nodes, one model.
                nodes: vec![
                    node.clone(),
                    symbios_canvas_protocol::SceneNode::new(
                        symbios_canvas_protocol::NodeGeometry::Group(vec![node]),
                    ),
                ],
                camera: None,
                orbit: None,
                size: Some([320.0, 200.0]),
                background: None,
                ground: None,
                ambient: None,
                tonemapping: None,
                models: [(hash, facts)].into(),
                bounds: Some([[-0.5; 3], [0.5; 3]]),
            },
        }];
        let (wake, _wakes) = mpsc::channel();
        let texts = |shown: &mut Shown, loader: &Loader| -> Vec<String> {
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                shown.draw(
                    ui,
                    &items,
                    None,
                    loader,
                    &mut Controls::still(&State::new()),
                )
            });
            // No renderer takes the frame's textures; egui wants that said.
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        };
        let plain = "3D view, 3 nodes, 1 model".to_owned();
        // A loader without stages, as a canvas without a renderer and the stand-in have.
        let loader = Loader::start(store.clone(), Waker::Headless(wake.clone())).unwrap();
        assert!(texts(&mut Shown::default(), &loader).contains(&plain));
        // With stages, a scene drawn off any board has no stage to ask, and is a plain panel too.
        let link = crate::views::Link::default();
        let staged = Loader::start(store, Waker::Headless(wake))
            .unwrap()
            .with_views(link.clone());
        assert!(texts(&mut Shown::default(), &staged).contains(&plain));
        // On a board, it asks the stage for its scene, and says "loading" until the stage has a picture.
        let mut shown = Shown::default();
        shown.on_board(&Id::new("s1").unwrap(), &Id::new("plan").unwrap());
        let drawn = texts(&mut shown, &staged);
        assert!(!drawn.contains(&plain), "{drawn:?}");
        assert!(
            !crate::views::all_ready(&link),
            "the scene was asked of its stage"
        );
    }

    #[test]
    fn only_the_scenes_in_sight_are_asked_of_their_stages() {
        let dir = TestDir::new("shown-scene-sight");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let node: symbios_canvas_protocol::SceneNode =
            serde_json::from_value(serde_json::json!({"box": [1, 1, 1]})).unwrap();
        let items: Vec<HeldItem> = (0..8)
            .map(|number| HeldItem {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: Id::new(format!("view-{number}")).unwrap(),
                title: None,
                caption: None,
                content: HeldContent::Scene {
                    nodes: vec![node.clone()],
                    camera: None,
                    orbit: None,
                    size: Some([400.0, 300.0]),
                    background: None,
                    ground: None,
                    ambient: None,
                    tonemapping: None,
                    models: Default::default(),
                    bounds: Some([[-0.5; 3], [0.5; 3]]),
                },
            })
            .collect();
        let (wake, _wakes) = mpsc::channel();
        let link = crate::views::Link::default();
        let loader = Loader::start(store, Waker::Headless(wake))
            .unwrap()
            .with_views(link.clone());
        let mut shown = Shown::default();
        shown.on_board(&Id::new("s1").unwrap(), &Id::new("plan").unwrap());
        let ctx = egui::Context::default();
        let screen = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };

        // No renderer takes the frames' textures; egui wants that said.
        ctx.run_ui(screen, |ui| {
            shown.draw(
                ui,
                &items,
                None,
                &loader,
                &mut Controls::still(&State::new()),
            )
        })
        .textures_delta
        .clear();

        let asked = crate::views::wanted_items(&link);
        assert!(!asked.is_empty() && asked.len() < 4, "{asked:?}");
        assert_eq!(
            asked,
            items[..asked.len()]
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            "the first ones, at the top: a scene below the window is not asked of its stage"
        );
    }

    #[test]
    fn a_rows_shares_follow_its_weights_and_a_weight_that_is_no_positive_number_counts_as_none() {
        let row = |weights: &[f64]| -> Vec<Node> {
            weights
                .iter()
                .map(|weight| Node {
                    weight: *weight,
                    ..Node::new(Part::Item(Id::new("a").unwrap()))
                })
                .collect()
        };

        assert_eq!(row_shares(&row(&[2.0, 1.0, 1.0])), [0.5, 0.25, 0.25]);
        assert_eq!(
            row_shares(&row(&[1e308, 1e-308])),
            [1.0, 1e-308 / 1e308],
            "no product overflows"
        );
        assert_eq!(row_shares(&row(&[3.0, f64::NAN, -1.0])), [1.0, 0.0, 0.0]);
        assert_eq!(row_shares(&row(&[0.0, f64::INFINITY])), [0.5, 0.5]);
        assert_eq!(
            row_shares(&row(&[1e308, 1e308, 1e308])),
            [1.0 / 3.0; 3],
            "past what a number holds, shared evenly"
        );
        assert!(row_shares(&[]).is_empty());
    }

    #[test]
    fn a_layout_shares_a_rows_width_by_weight_stacks_a_column_and_the_items_it_does_not_name_follow_below()
     {
        let dir = TestDir::new("shown-layout");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                id.as_bytes(),
            )
        };
        let items = [text("before"), text("after"), text("under"), text("note")];
        let layout: Node = serde_json::from_value(serde_json::json!({
            "row": [{"column": [{"item": "before"}, {"item": "under"}], "weight": 2}, {"item": "after"}]
        }))
        .unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();

        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            shown.draw(
                ui,
                &items,
                Some(&layout),
                &loader,
                &mut Controls::still(&State::new()),
            )
        });
        output.textures_delta.clear();

        let at = |title: &str| -> egui::Pos2 {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == title => Some(text.pos),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("`{title}` was not drawn"))
        };
        let (before, after, under, note) = (
            at("The before"),
            at("The after"),
            at("The under"),
            at("The note"),
        );
        // The whole screen, 10,000 points wide, is the board here: the column takes two thirds of it.
        assert!(
            (after.x - before.x - 10_000.0 * 2.0 / 3.0).abs() < 20.0,
            "{before:?} {after:?}"
        );
        assert_eq!(after.y, before.y, "side by side, at the top");
        assert!(
            under.x == before.x && under.y > before.y,
            "{before:?} {under:?}"
        );
        assert!(
            note.x == before.x && note.y > under.y,
            "below the layout: {under:?} {note:?}"
        );
    }

    #[test]
    fn one_file_shown_as_a_text_and_as_a_document_is_kept_ready_as_each() {
        let dir = TestDir::new("shown-kinds");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let bytes = b"# Not a heading in a text";
        let items = [
            held(
                &store,
                "as-text",
                |hash, size| HeldContent::Text { hash, size },
                bytes,
            ),
            held(
                &store,
                "as-doc",
                |hash, size| HeldContent::Markdown { hash, size },
                bytes,
            ),
        ];

        let shown = draw_until_ready(store, &items);

        let mut kinds: Vec<&str> = shown
            .entries
            .values()
            .map(|kept| match kept.entry {
                Entry::Text { .. } => "text",
                Entry::Markdown { .. } => "markdown",
                _ => "other",
            })
            .collect();
        kinds.sort_unstable();
        assert_eq!(kinds, ["markdown", "text"]);
    }

    #[test]
    fn a_content_that_could_not_be_made_ready_is_asked_for_again_after_a_while() {
        let dir = TestDir::new("shown-retry");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items = [held(
            &store,
            "note",
            |hash, size| HeldContent::Text { hash, size },
            b"the plan",
        )];
        let mut shown = draw_until_ready(store.clone(), &items);
        let key = (
            Kind::of(&items[0].content).unwrap().0.to_owned(),
            Kind::Text,
            None,
        );
        let failed = |at: Instant| Kept {
            entry: Entry::Failed {
                why: "spoiled".into(),
                at,
            },
            bytes: 7,
            drawn: 0,
        };
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let ctx = egui::Context::default();
        let draw = |shown: &mut Shown| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                shown.draw(
                    ui,
                    &items,
                    None,
                    &loader,
                    &mut Controls::still(&State::new()),
                )
            })
            .textures_delta
            .clear();
        };

        shown.entries.insert(key.clone(), failed(Instant::now()));
        draw(&mut shown);
        let recent = matches!(shown.entries[&key].entry, Entry::Failed { .. });
        let long_ago = Instant::now().checked_sub(RETRY_AFTER).unwrap();
        shown.entries.insert(key.clone(), failed(long_ago));
        draw(&mut shown);

        assert!(recent, "a failure just now is not asked for again at once");
        assert!(
            matches!(shown.entries[&key].entry, Entry::Loading),
            "one that failed a while ago is asked for again"
        );
    }

    /// The texts one run of egui draws of `items`, laid out by `layout` when given, with the values `values`, on a
    /// screen 800 by 600 points, and what the controls noted of the pass.
    fn drawn_live(
        items: &[HeldItem],
        layout: Option<serde_json::Value>,
        values: serde_json::Value,
    ) -> (Vec<String>, crate::controls::Drawn) {
        let dir = TestDir::new("shown-live");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let layout: Option<Node> = layout.map(|layout| serde_json::from_value(layout).unwrap());
        let values: State = serde_json::from_value(values).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut drawn = None;
        let mut output = ctx.run_ui(input, |ui| {
            let mut controls = Controls::still(&values);
            shown.draw(ui, items, layout.as_ref(), &loader, &mut controls);
            drawn = Some(controls.finish());
        });
        output.textures_delta.clear();
        let texts = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        (texts, drawn.unwrap())
    }

    fn item(json: serde_json::Value) -> HeldItem {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn each_live_property_is_drawn_as_its_expression_gives_it_with_the_boards_values() {
        let v = |name: &str| serde_json::json!({"value": name});
        let items = [
            item(serde_json::json!({
                "id": "note", "title": "Note", "caption": "its caption",
                "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 3},
                "live": {
                    "shown": v("more"),
                    "title": {"format": ["Note {}", v("count")]},
                    "caption": {"choose": [{"gt": [v("count"), 5]}, "many", ""]},
                    "text": {"format": ["{} so far", v("count")]},
                },
            })),
            item(serde_json::json!({
                "id": "doc",
                "content": {"kind": "markdown", "hash": "00000000000000000000000000000000", "size": 3},
                "live": {"markdown": {"format": ["# Count {}", v("count")]}},
            })),
            item(serde_json::json!({
                "id": "add", "content": {"kind": "button", "label": "Add", "value": "count"},
                "live": {
                    "label": {"format": ["Add ({})", v("count")]},
                    "enabled": {"lt": [v("count"), 5]},
                },
            })),
            item(serde_json::json!({
                "id": "name", "content": {"kind": "field", "label": "Name", "value": "name"},
                "live": {"label": {"choose": [{"eq": [v("name"), ""]}, "", "Your name"]}},
            })),
        ];

        let (texts, drawn) = drawn_live(
            &items,
            None,
            serde_json::json!({"more": false, "count": 3, "name": ""}),
        );
        assert!(!texts.iter().any(|text| text.contains("Note")), "{texts:?}");
        assert!(drawn.hidden.contains(&Id::new("note").unwrap()));
        assert!(!drawn.items.contains_key(&Id::new("note").unwrap()));
        for text in ["Count 3", "Add (3)"] {
            assert!(
                texts.iter().any(|drawn| drawn == text),
                "`{text}` in {texts:?}"
            );
        }
        assert!(drawn.disabled.is_empty(), "3 is below 5: enabled");
        assert!(
            !texts
                .iter()
                .any(|text| text == "Name" || text == "Your name"),
            "an empty live label draws none: {texts:?}"
        );

        let (texts, drawn) = drawn_live(
            &items,
            None,
            serde_json::json!({"more": true, "count": 6, "name": "Ada"}),
        );
        for text in [
            "Note 6",
            "many",
            "6 so far",
            "Count 6",
            "Add (6)",
            "Your name",
        ] {
            assert!(
                texts.iter().any(|drawn| drawn == text),
                "`{text}` in {texts:?}"
            );
        }
        for text in ["Note", "its caption", "Add", "Name"] {
            assert!(
                !texts.iter().any(|drawn| drawn == text),
                "`{text}` in {texts:?}"
            );
        }
        assert!(drawn.hidden.is_empty());
        assert_eq!(
            drawn.disabled.iter().map(Id::as_str).collect::<Vec<_>>(),
            ["add"],
            "6 is not below 5: drawn greyed"
        );
        assert!(
            drawn.places.contains_key(&Id::new("add").unwrap()),
            "still drawn"
        );
    }

    /// What one run of egui draws of `items`, as [`drawn_live`] draws them: every shape, with its clip, the theme's
    /// colours, and where each item was drawn.
    fn drawn_shapes(
        items: &[HeldItem],
        values: serde_json::Value,
    ) -> (
        Vec<egui::epaint::ClippedShape>,
        egui::Visuals,
        HashMap<Id, crate::controls::Place>,
    ) {
        let (shapes, visuals, drawn) = drawn_laid_out(items, None, values);
        (shapes, visuals, drawn.items)
    }

    /// What one run of egui draws of `items`, laid out by `layout`, as [`drawn_live`] draws them: every shape, with
    /// its clip, the theme's colours, and what the controls noted, where each item and each control was drawn.
    fn drawn_laid_out(
        items: &[HeldItem],
        layout: Option<serde_json::Value>,
        values: serde_json::Value,
    ) -> (
        Vec<egui::epaint::ClippedShape>,
        egui::Visuals,
        crate::controls::Drawn,
    ) {
        let layout: Option<Node> = layout.map(|layout| serde_json::from_value(layout).unwrap());
        let dir = TestDir::new("shown-marks");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let values: State = serde_json::from_value(values).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut drawn = None;
        let mut output = ctx.run_ui(input, |ui| {
            let mut controls = Controls::still(&values);
            shown.draw(ui, items, layout.as_ref(), &loader, &mut controls);
            drawn = Some(controls.finish());
        });
        output.textures_delta.clear();
        (
            output.shapes,
            ctx.global_style().visuals.clone(),
            drawn.unwrap(),
        )
    }

    /// The rects drawn with a line of `colour`, `width` points wide, with their clips.
    fn stroked(
        shapes: &[egui::epaint::ClippedShape],
        colour: egui::Color32,
        width: f32,
    ) -> Vec<(egui::Rect, egui::Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.stroke.color == colour && rect.stroke.width == width =>
                {
                    Some((rect.rect, clipped.clip_rect))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_marked_item_is_framed_round_what_it_draws_in_the_accent_colour_and_one_not_marked_is_not()
    {
        let text = |id: &str, mark: bool| {
            item(serde_json::json!({
                "id": id, "title": "A note", "caption": "its caption", "mark": mark,
                "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 3},
            }))
        };
        let items = [
            text("plain", false),
            text("marked", true),
            text("after", false),
        ];

        let (shapes, visuals, places) = drawn_shapes(&items, serde_json::json!({}));
        let (unmarked, _, _) = drawn_shapes(&[text("marked", false)], serde_json::json!({}));
        let accent = visuals.selection.stroke.color;

        let frames = stroked(&shapes, accent, 2.0);
        let place = places[&Id::new("marked").unwrap()].rect;
        assert_eq!(frames.len(), 1, "one frame: {frames:?}");
        let frame = frames[0].0;
        assert_eq!(
            (frame.left(), frame.top(), frame.bottom()),
            (place.left() - 3.0, place.top() + 4.0, place.bottom() + 2.0),
            "round the marked item, off it as before"
        );
        // Round its title, its text and its caption, which are narrower than its place: not round the rest of it.
        let words: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if place.contains_rect(text.visual_bounding_rect()) => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect();
        assert!(words.len() >= 2, "{words:?}");
        let widest = words
            .iter()
            .map(|words| words.right())
            .fold(place.left(), f32::max);
        assert!(
            words.iter().all(|words| frame.contains_rect(*words)),
            "{frame:?} round {words:?}"
        );
        assert!(
            frame.right() < widest + 3.0 + 4.0 && frame.right() < place.right(),
            "{frame:?}, its words to {widest}, its place {place:?}"
        );
        assert!(
            frames[0].0.bottom() < places[&Id::new("after").unwrap()].rect.top() + 8.0,
            "the frame keeps out of the next item's words"
        );
        assert!(stroked(&unmarked, accent, 2.0).is_empty());
    }

    #[test]
    fn a_marked_button_in_a_row_is_framed_round_the_button_and_an_image_as_wide_as_its_place_as_before()
     {
        let button = |id: &str, mark: bool| {
            item(serde_json::json!({
                "id": id, "mark": mark, "content": {"kind": "button", "label": id, "value": "answer"},
            }))
        };
        // A question board's row: Yes, marked, and No, each in half of the row.
        let (shapes, visuals, drawn) = drawn_laid_out(
            &[button("Yes", true), button("No", false)],
            Some(serde_json::json!({"row": [{"item": "Yes"}, {"item": "No"}]})),
            serde_json::json!({}),
        );
        let frames = stroked(&shapes, visuals.selection.stroke.color, 2.0);
        assert_eq!(frames.len(), 1, "{frames:?}");
        let frame = frames[0].0;
        let yes = Id::new("Yes").unwrap();
        let (place, control) = (drawn.items[&yes].rect, drawn.places[&yes].rect);
        assert!(place.width() > 300.0, "half of the row: {place:?}");
        assert!(control.width() < 100.0, "the button: {control:?}");
        for (side, off) in [
            ("left", control.left() - frame.left()),
            ("top", control.top() - frame.top()),
            ("right", frame.right() - control.right()),
            ("bottom", frame.bottom() - control.bottom()),
        ] {
            assert!(
                (0.0..=5.0).contains(&off),
                "{side}: {off} points off the button {control:?}: {frame:?}"
            );
        }

        // An image as wide as its place: framed round its place, as before.
        let image = item(serde_json::json!({
            "id": "photo", "mark": true, "title": "A photo",
            "content": {"kind": "image", "hash": "00000000000000000000000000000000", "format": "png", "size": 3,
                        "width": 4000, "height": 1000},
        }));
        let (shapes, visuals, drawn) = drawn_laid_out(&[image], None, serde_json::json!({}));
        let frames = stroked(&shapes, visuals.selection.stroke.color, 2.0);
        let place = drawn.items[&Id::new("photo").unwrap()].rect;
        assert_eq!(
            frames.iter().map(|(frame, _)| *frame).collect::<Vec<_>>(),
            [egui::Rect::from_min_max(
                egui::pos2(place.left() - 3.0, place.top() + 4.0),
                place.max + egui::vec2(3.0, 2.0)
            )],
            "round its place, which its picture fills"
        );
    }

    /// Items drawn pass after pass in one egui context, as the window draws the board in front, with live controls,
    /// their contents made ready from a store by loaders of their own.
    struct Passes {
        ctx: egui::Context,
        shown: Shown,
        loader: Loader,
        values: State,
        /// The board's notes, which its items show.
        notes: Vec<Note>,
        /// The board's layout, none for a column of its items.
        layout: Option<Node>,
        /// The board's transitions.
        transitions: Vec<symbios_canvas_protocol::track::Transition>,
        /// The spot the last pass picked for a note, as a click on a badge picks its item.
        picked: Option<Spot>,
        time: f64,
    }

    /// Draws the badge of `count` notes of an item where `at` says ([`badge_of`], [`paint_badge`]), and gives back its
    /// rect.
    fn draw_badge(ui: &egui::Ui, at: Badge, count: usize) -> egui::Rect {
        let (badge, galley) = badge_of(ui, at, count);
        paint_badge(ui.painter(), badge, galley, ui.visuals());
        badge
    }

    /// What a pass drew: every shape, with its clip, and where each item was drawn.
    type Pass = (
        Vec<egui::epaint::ClippedShape>,
        HashMap<Id, crate::controls::Place>,
    );

    /// How far the clock moves in a pass, in seconds: a frame at 60 frames a second.
    const FRAME: f64 = 1.0 / 60.0;

    impl Passes {
        fn new(store: Store) -> Self {
            let (wake, _wakes) = mpsc::channel();
            Self {
                ctx: egui::Context::default(),
                shown: Shown::default(),
                loader: Loader::start(store, Waker::Headless(wake)).unwrap(),
                values: State::new(),
                notes: Vec::new(),
                layout: None,
                transitions: Vec::new(),
                picked: None,
                time: 0.0,
            }
        }

        /// One pass of `items` on a screen of `size`, `after` seconds after the pass before, with `events`.
        fn pass(
            &mut self,
            items: &[HeldItem],
            size: egui::Vec2,
            after: f64,
            events: Vec<egui::Event>,
        ) -> Pass {
            self.time += after;
            self.shown.take_ready(&self.loader, &self.ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            let (shown, loader, values) = (&mut self.shown, &self.loader, &self.values);
            let (notes, layout) = (&self.notes, self.layout.as_ref());
            let (transitions, now) = (&self.transitions, self.time);
            let (mut places, mut picked) = (HashMap::new(), None);
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut controls = Controls::live(values, egui::Id::new("board"))
                    .with_notes(notes)
                    .with_transitions(transitions, now);
                shown.draw(ui, items, layout, loader, &mut controls);
                let drawn = controls.finish();
                (places, picked) = (drawn.items, drawn.picked);
            });
            output.textures_delta.clear();
            self.picked = picked;
            (output.shapes, places)
        }

        /// Passes of `items` on a screen of `size` until every content asked for is ready, and one after.
        fn ready(&mut self, items: &[HeldItem], size: egui::Vec2) -> Pass {
            let until = Instant::now() + Duration::from_secs(20);
            self.pass(items, size, FRAME, Vec::new());
            while self.shown.waiting() {
                assert!(Instant::now() < until, "the contents are made ready");
                thread::sleep(Duration::from_millis(5));
                self.pass(items, size, FRAME, Vec::new());
            }
            self.pass(items, size, FRAME, Vec::new())
        }

        /// The theme's accent colour, and the rim's.
        fn colours(&self) -> (egui::Color32, egui::Color32) {
            let visuals = &self.ctx.global_style().visuals;
            (visuals.selection.stroke.color, visuals.extreme_bg_color)
        }
    }

    /// An image item of `size` pixels, without a title or a caption, its content a PNG of that size put in `store`,
    /// marked as `marks` says.
    fn photo(store: &Store, id: &str, size: [u32; 2], marks: serde_json::Value) -> HeldItem {
        let mut photo = held(
            store,
            id,
            |hash, bytes| HeldContent::Image {
                hash,
                format: symbios_canvas_protocol::ImageFormat::Png,
                size: bytes,
                width: size[0],
                height: size[1],
                alt: None,
            },
            &png(size[0], size[1]),
        );
        photo.title = None;
        photo.caption = None;
        photo.marks = serde_json::from_value(marks).unwrap();
        photo
    }

    /// Where an image of `size` points, as `item` was drawn, is: below the room above its title, which it has none of.
    fn image_place(item: &crate::controls::Place, size: egui::Vec2) -> egui::Rect {
        egui::Rect::from_min_size(item.rect.min + egui::vec2(0.0, 8.0), size)
    }

    /// The words drawn, each with where its galley was drawn and its clip.
    fn words_drawn(
        shapes: &[egui::epaint::ClippedShape],
    ) -> Vec<(Arc<egui::Galley>, egui::Pos2, egui::Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((text.galley.clone(), text.pos, clipped.clip_rect)),
                _ => None,
            })
            .collect()
    }

    /// The rects filled with `fill`, in the order drawn.
    fn filled(shapes: &[egui::epaint::ClippedShape], fill: egui::Color32) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
                _ => None,
            })
            .collect()
    }

    /// The centres and radii of the rings drawn in `colour`.
    fn rings(
        shapes: &[egui::epaint::ClippedShape],
        colour: egui::Color32,
    ) -> Vec<(egui::Pos2, f32)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Circle(circle) if circle.stroke.color == colour => {
                    Some((circle.center, circle.radius))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_images_marks_are_drawn_over_it_as_it_is_scaled_with_their_words_and_cut_at_its_edges() {
        let dir = TestDir::new("shown-image-marks");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let photo = photo(
            &store,
            "photo",
            [200, 100],
            serde_json::json!([
                {"at": [20, 10], "size": [50, 30], "label": "here"},
                {"at": [150, 50]},
                {"at": [180, 90], "size": [100, 100]},
                {"at": [300, 10], "size": [5, 5], "label": "past its edge"}
            ]),
        );
        let mut large = photo.clone();
        large.id = Id::new("large").unwrap();
        if let HeldContent::Image { width, height, .. } = &mut large.content {
            // The same picture stored at four times the size: drawn at the board's width, half of it.
            (*width, *height) = (1568, 784);
        }
        large.marks =
            serde_json::from_value(serde_json::json!([{"at": [784, 392], "size": [392, 196]}]))
                .unwrap();
        let items = [photo, large];
        let mut passes = Passes::new(store);

        let (shapes, places) = passes.ready(&items, egui::vec2(800.0, 600.0));
        let (accent, rim) = passes.colours();

        let place = image_place(
            &places[&Id::new("photo").unwrap()],
            egui::vec2(200.0, 100.0),
        );
        let at = |x: f32, y: f32| place.min + egui::vec2(x, y);
        let lines = stroked(&shapes, accent, 2.0);
        assert_eq!(
            lines
                .iter()
                .map(|(rect, _)| *rect)
                .take(2)
                .collect::<Vec<_>>(),
            [
                egui::Rect::from_min_max(at(20.0, 10.0), at(70.0, 40.0)),
                egui::Rect::from_min_max(at(180.0, 90.0), at(200.0, 100.0)),
            ],
            "a rectangle at its pixels, and one past the edge cut to it; one wholly past it draws nothing"
        );
        assert!(
            lines.iter().take(2).all(|(_, clip)| *clip == place),
            "cut at the image's edges"
        );
        assert_eq!(
            stroked(&shapes, rim, 4.0).len(),
            3,
            "each line over a rim that shows on any picture"
        );
        assert_eq!(rings(&shapes, accent), [(at(150.0, 50.0), RING_RADIUS)]);
        let words: Vec<(String, egui::Pos2)> = words_drawn(&shapes)
            .into_iter()
            .map(|(galley, pos, _)| (galley.text().to_owned(), pos))
            .collect();
        assert_eq!(
            words,
            [(
                "here".to_owned(),
                at(20.0 + WORDS_PAD, 40.0 + WORDS_GAP + WORDS_PAD)
            )],
            "its words below the rectangle, on their patch; those of a mark past the edge are not drawn"
        );
        // Scaled to the board's width: the region's pixels are the place's at the image's scale.
        let large = places[&Id::new("large").unwrap()].rect;
        let scaled = egui::Rect::from_min_size(
            large.min + egui::vec2(0.0, 8.0),
            egui::vec2(large.width(), large.width() / 2.0),
        );
        assert_eq!(
            lines[2].0,
            egui::Rect::from_min_max(
                scaled.min + scaled.size() / 2.0,
                scaled.min + scaled.size() * 0.75
            )
        );
        assert!(large.width() < 1568.0, "drawn smaller than it is stored");
    }

    #[test]
    fn a_marks_words_show_on_one_line_cut_to_40_characters_and_to_the_images_width_and_none_on_one_too_narrow()
     {
        let dir = TestDir::new("shown-mark-words");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let long = "the crack that runs along the left wall, from the door down";
        let items = [
            photo(
                &store,
                "wide",
                [400, 200],
                serde_json::json!([
                    {"at": [10, 10], "size": [50, 20], "label": long},
                    {"at": [10, 120], "size": [20, 20], "label": "ok"},
                    {"at": [200, 120], "size": [20, 20], "label": "two\nlines"}
                ]),
            ),
            photo(
                &store,
                "narrow",
                [120, 60],
                serde_json::json!([{"at": [5, 5], "size": [20, 10], "label": "a long label of words that runs on"}]),
            ),
            photo(
                &store,
                "tiny",
                [20, 20],
                serde_json::json!([{"at": [2, 2], "size": [4, 4], "label": "words here"}]),
            ),
        ];
        let mut passes = Passes::new(store);

        let (shapes, _) = passes.ready(&items, egui::vec2(800.0, 600.0));

        let words = words_drawn(&shapes);
        let drawn: Vec<(String, bool, String)> = words
            .iter()
            .map(|(galley, _, _)| {
                let line: String = galley.rows[0]
                    .row
                    .glyphs
                    .iter()
                    .map(|glyph| glyph.chr)
                    .collect();
                (galley.text().to_owned(), galley.elided, line)
            })
            .collect();
        let forty = format!("{}…", long.chars().take(40).collect::<String>());
        assert_eq!(
            drawn[..3],
            [
                (forty.clone(), false, forty),
                ("ok".to_owned(), false, "ok".to_owned()),
                ("two lines".to_owned(), false, "two lines".to_owned()),
            ],
            "cut to 40 characters, short words whole, and one line"
        );
        assert_eq!(drawn.len(), 4, "the tiny image shows none: {drawn:?}");
        let (narrow, _, clip) = &words[3];
        let (text, elided, line) = &drawn[3];
        assert_eq!(text, "a long label of words that runs on");
        assert!(*elided && line.ends_with('…'), "{line}");
        assert!(line.chars().count() > MARK_WORDS_FEWEST, "{line}");
        assert!(
            narrow.size().x <= 120.0 - 2.0 * WORDS_PAD,
            "within the image's width: {:?}",
            narrow.size()
        );
        assert_eq!(clip.width(), 120.0, "cut at the narrow image's edges");
        assert!(words.iter().all(|(galley, _, _)| galley.rows.len() == 1));
    }

    #[test]
    fn a_marks_words_go_beside_it_on_a_patch_the_picture_shows_through_and_never_on_it() {
        let dir = TestDir::new("shown-mark-patches");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items = [photo(
            &store,
            "photo",
            [400, 200],
            serde_json::json!([
                {"at": [150, 40], "size": [100, 40], "label": "middle"},
                {"at": [150, 170], "size": [100, 25], "label": "bottom"},
                {"at": [60, 150], "label": "ring"},
                {"at": [395, 30], "label": "edge"},
                {"at": [370, 100], "size": [20, 10], "label": "a little further"}
            ]),
        )];
        let mut passes = Passes::new(store);

        let (shapes, places) = passes.ready(&items, egui::vec2(800.0, 600.0));
        let (accent, rim) = passes.colours();

        let place = image_place(
            &places[&Id::new("photo").unwrap()],
            egui::vec2(400.0, 200.0),
        );
        let at = |x: f32, y: f32| place.min + egui::vec2(x, y);
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        let patches = filled(&shapes, rim.gamma_multiply(WORDS_OPACITY));
        assert_eq!(patches.len(), 5, "{patches:?}");
        assert!(rim.gamma_multiply(WORDS_OPACITY).a() < 255, "translucent");
        let regions: Vec<egui::Rect> = stroked(&shapes, accent, 2.0)
            .into_iter()
            .map(|(rect, _)| rect)
            .collect();
        let circles = rings(&shapes, accent);
        let marked = [
            regions[0],
            regions[1],
            egui::Rect::from_center_size(circles[0].0, egui::Vec2::splat(2.0 * RING_RADIUS)),
            egui::Rect::from_center_size(circles[1].0, egui::Vec2::splat(2.0 * RING_RADIUS)),
            regions[2],
        ];
        for (patch, region) in patches.iter().zip(marked) {
            assert!(!patch.intersects(region), "{patch:?} on {region:?}");
        }
        // Below a rectangle; above one with no room below; right of a ring; left of one with no room right.
        let beside = [
            near(patches[0].min.x, at(150.0, 0.0).x)
                && near(patches[0].min.y, at(0.0, 80.0 + WORDS_GAP).y),
            near(patches[1].min.x, at(150.0, 0.0).x)
                && near(patches[1].max.y, at(0.0, 170.0 - WORDS_GAP).y),
            near(patches[2].min.x, at(60.0 + RING_RADIUS + WORDS_GAP, 0.0).x)
                && near(patches[2].center().y, at(0.0, 150.0).y),
            near(patches[3].max.x, at(395.0 - RING_RADIUS - WORDS_GAP, 0.0).x)
                && near(patches[3].center().y, at(0.0, 30.0).y),
            // Kept inside the image along the side: moved left to fit.
            near(patches[4].min.y, at(0.0, 110.0 + WORDS_GAP).y)
                && near(patches[4].max.x, place.right())
                && patches[4].min.x < at(370.0, 0.0).x,
        ];
        assert_eq!(beside, [true; 5], "{patches:?} in {place:?}");
        for patch in &patches {
            assert!(
                place.expand(0.01).contains_rect(*patch),
                "{patch:?} inside {place:?}"
            );
        }
    }

    #[test]
    fn only_an_image_in_sight_whose_picture_is_there_shows_its_marks() {
        let dir = TestDir::new("shown-marks-in-sight");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let mark =
            |words: &str| serde_json::json!([{"at": [20, 10], "size": [50, 30], "label": words}]);
        let mut gone = photo(&store, "gone", [200, 100], mark("three"));
        // A content the store lacks: it fails to load.
        if let HeldContent::Image { hash, .. } = &mut gone.content {
            *hash = "0e7d91c4b2f35a6819e2d3c4b5a69788".into();
        }
        let items = [
            photo(&store, "first", [200, 100], mark("one")),
            photo(&store, "second", [200, 101], mark("two")),
            gone,
        ];
        let mut passes = Passes::new(store);
        let (accent, _) = passes.colours();
        let shown = |shapes: &[egui::epaint::ClippedShape]| -> (usize, Vec<String>) {
            let words = words_drawn(shapes)
                .into_iter()
                .map(|(galley, _, _)| galley.text().to_owned())
                .filter(|text| text != "loading…" && !text.starts_with("this content"))
                .collect();
            (stroked(shapes, accent, 2.0).len(), words)
        };

        let (all, places) = passes.ready(&items, egui::vec2(800.0, 600.0));
        let first = image_place(
            &places[&Id::new("first").unwrap()],
            egui::vec2(200.0, 100.0),
        );
        let second = image_place(
            &places[&Id::new("second").unwrap()],
            egui::vec2(200.0, 101.0),
        );
        // A screen that ends just above the second image: its picture is kept, but none of it is in sight.
        let height = second.top() - 2.0;
        let (short, _) = passes.pass(&items, egui::vec2(800.0, height), FRAME, Vec::new());

        assert_eq!(
            shown(&all),
            (2, vec!["one".to_owned(), "two".to_owned()]),
            "none over the image that failed to load"
        );
        assert!(first.bottom() < height, "{first:?} in sight");
        assert_eq!(shown(&short), (1, vec!["one".to_owned()]));
    }

    #[test]
    fn the_pointer_over_a_mark_shows_its_whole_words_in_place_of_the_images_own() {
        let dir = TestDir::new("shown-mark-tooltips");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let clicked = "the crack that runs along the left wall, from the door to the floor";
        let plain = "the stain under the window, as large as a hand and darker at its edge";
        let mut photo_with_do = photo(
            &store,
            "clicked",
            [300, 150],
            serde_json::json!([{"at": [20, 20], "size": [60, 40], "label": clicked}]),
        );
        photo_with_do.actions =
            serde_json::from_value(serde_json::json!([{"send": "picked"}])).unwrap();
        let mut without_do = photo(
            &store,
            "plain",
            [300, 151],
            serde_json::json!([{"at": [20, 20], "size": [60, 40], "label": plain}]),
        );
        if let HeldContent::Image { alt, .. } = &mut without_do.content {
            *alt = Some("the whole picture".into());
        }
        let items = [photo_with_do, without_do];
        let mut passes = Passes::new(store);
        let size = egui::vec2(800.0, 700.0);
        let (_, places) = passes.ready(&items, size);
        let image = |id: &str, height: f32| {
            image_place(&places[&Id::new(id).unwrap()], egui::vec2(300.0, height))
        };
        // The pointer moved to `spot` and kept still there for a second: the words of each tooltip drawn in the pass
        // after, as egui sizes a tooltip it opens unseen first.
        let mut rest_at = |spot: egui::Pos2| -> Vec<String> {
            passes.pass(&items, size, FRAME, vec![egui::Event::PointerMoved(spot)]);
            passes.pass(&items, size, 1.0, Vec::new());
            let (shapes, _) = passes.pass(&items, size, FRAME, Vec::new());
            words_drawn(&shapes)
                .into_iter()
                .map(|(galley, _, _)| galley.text().to_owned())
                .filter(|text| [clicked, plain, "the whole picture"].contains(&text.as_str()))
                .collect()
        };

        let over_clicked = rest_at(image("clicked", 150.0).min + egui::vec2(50.0, 40.0));
        let beside_clicked = rest_at(image("clicked", 150.0).min + egui::vec2(250.0, 120.0));
        let over_plain = rest_at(image("plain", 151.0).min + egui::vec2(50.0, 40.0));
        let beside_plain = rest_at(image("plain", 151.0).min + egui::vec2(250.0, 120.0));

        assert_eq!(
            over_clicked,
            [clicked],
            "over the click an item with a `do` takes"
        );
        assert!(beside_clicked.is_empty(), "{beside_clicked:?}");
        assert_eq!(over_plain, [plain], "in place of the image's own words");
        assert_eq!(beside_plain, ["the whole picture"]);
    }

    /// A note of the agent's, number `number`, on `item`, at `point` when it is at one, that says `text`.
    fn note(number: u64, item: &str, point: Option<[u32; 2]>, text: &str) -> Note {
        Note {
            note: number,
            by: crate::boards::Source::Agent,
            time: 1.0,
            item: Some(Id::new(item).unwrap()),
            point,
            at: None,
            node: None,
            to: None,
            text: text.into(),
            event: None,
        }
    }

    /// The centres and radii of the circles filled with `fill`, with their clips.
    fn discs(
        shapes: &[egui::epaint::ClippedShape],
        fill: egui::Color32,
    ) -> Vec<(egui::Pos2, f32, egui::Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Circle(circle) if circle.fill == fill => {
                    Some((circle.center, circle.radius, clipped.clip_rect))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_notes_pin_is_drawn_at_its_pixel_as_the_image_is_scaled_over_its_marks_and_cut_at_its_edges()
     {
        let dir = TestDir::new("shown-note-pins");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let photo = photo(
            &store,
            "photo",
            [200, 100],
            serde_json::json!([{"at": [140, 40], "size": [20, 20]}]),
        );
        let mut large = photo.clone();
        large.id = Id::new("large").unwrap();
        large.marks = Vec::new();
        if let HeldContent::Image { width, height, .. } = &mut large.content {
            (*width, *height) = (1568, 784);
        }
        let items = [photo, large];
        let mut passes = Passes::new(store);
        passes.notes = vec![
            note(1, "photo", Some([150, 50]), "the glare"),
            note(2, "photo", Some([199, 0]), "the corner"),
            note(3, "photo", Some([150, 50]), "still the glare"),
            note(4, "photo", Some([300, 10]), "past its edge"),
            note(5, "large", Some([784, 392]), "the middle"),
        ];

        let (shapes, places) = passes.ready(&items, egui::vec2(800.0, 600.0));
        let (accent, rim) = passes.colours();

        let place = image_place(
            &places[&Id::new("photo").unwrap()],
            egui::vec2(200.0, 100.0),
        );
        let large = places[&Id::new("large").unwrap()].rect;
        let scaled = egui::Rect::from_min_size(
            large.min + egui::vec2(0.0, 8.0),
            egui::vec2(large.width(), large.width() / 2.0),
        );
        let pins = discs(&shapes, accent);
        assert_eq!(
            pins.iter()
                .map(|(centre, radius, _)| (*centre, *radius))
                .collect::<Vec<_>>(),
            [
                (place.min + egui::vec2(150.5, 50.5), PIN_RADIUS),
                (place.min + egui::vec2(199.5, 0.5), PIN_RADIUS),
                (
                    scaled.min
                        + egui::vec2(
                            784.5 / 1568.0 * scaled.width(),
                            392.5 / 784.0 * scaled.height()
                        ),
                    PIN_RADIUS
                ),
            ],
            "one pin a pixel, at its middle as the image is scaled; none for a point past the pixels"
        );
        assert_eq!(pins[0].2, place, "cut at the image's edges");
        assert_eq!(pins[2].2, scaled);
        let numbers: Vec<String> = words_drawn(&shapes)
            .into_iter()
            .map(|(galley, _, _)| galley.text().to_owned())
            .filter(|text| text.parse::<u64>().is_ok() || text.contains("note"))
            .collect();
        assert_eq!(
            numbers,
            ["3", "2", "1 note", "5"],
            "the latest number of the notes at a pixel, and the note past the edge in the item's badge"
        );
        // Over the mark's lines, which are drawn before it.
        let pin_at = shapes
            .iter()
            .position(|clipped| matches!(&clipped.shape, egui::Shape::Circle(circle) if circle.fill == accent))
            .unwrap();
        let mark_at = shapes
            .iter()
            .position(|clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.stroke.color == rim))
            .unwrap();
        assert!(mark_at < pin_at, "the pin is drawn over the mark");
    }

    #[test]
    fn an_items_notes_without_a_pin_are_a_badge_beside_what_it_draws_and_a_board_without_notes_draws_none()
     {
        let dir = TestDir::new("shown-note-badge");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                b"three short words",
            )
        };
        // Marked, so that its frame shows where the badge must stay clear of.
        let mut marked = text("second");
        marked.mark = true;
        let items = [text("first"), marked];
        let mut passes = Passes::new(store.clone());
        let (bare, _) = passes.ready(&items, egui::vec2(800.0, 600.0));
        passes.notes = vec![
            note(1, "second", None, "one"),
            // A point on an item that is no image shows in the badge too.
            note(2, "second", Some([1, 1]), "two"),
        ];

        let (shapes, places) = passes.pass(&items, egui::vec2(800.0, 600.0), FRAME, Vec::new());
        let (accent, _) = passes.colours();

        let second = places[&Id::new("second").unwrap()].rect;
        // What the item drew, its title, its text and its caption, from the top of its place: the box a mark frames.
        let drawn = words_drawn(&shapes)
            .into_iter()
            .filter(|(galley, at, _)| second.contains(*at) && !galley.text().ends_with("notes"))
            .map(|(galley, at, _)| at.x + galley.size().x)
            .fold(second.left(), f32::max);
        assert!(
            drawn < second.center().x,
            "the item draws far less than its place: to {drawn} of {second:?}"
        );
        let badges = filled(&shapes, accent);
        assert_eq!(badges.len(), 1, "{badges:?}");
        // Beside it, past the line of its frame, half the line's 2 points past the frame's rect, and the room past
        // that, from the top of its place.
        let frames = stroked(&shapes, accent, 2.0);
        assert_eq!(frames.len(), 1, "{frames:?}");
        let frame = frames[0].0;
        assert!(
            (frame.right() - (drawn + FRAME_OFF.x)).abs() < 0.1,
            "{frame:?} round what the item drew, to {drawn}"
        );
        assert!(
            (badges[0].left() - (frame.right() + 1.0 + BADGE_CLEAR)).abs() < 0.1
                && (badges[0].top() - (second.top() + 1.0)).abs() < 0.01
                && badges[0].right() < second.right(),
            "{:?} beside what the item drew, clear of its frame {frame:?}, from the top of {second:?}",
            badges[0]
        );
        assert!(
            words_drawn(&shapes)
                .iter()
                .any(|(galley, _, _)| galley.text() == "2 notes")
        );
        assert!(filled(&bare, accent).is_empty() && discs(&bare, accent).is_empty());
        assert_eq!(
            places[&Id::new("first").unwrap()].rect.height(),
            second.height(),
            "the badge takes no room"
        );
    }

    #[test]
    fn a_note_at_a_point_of_a_scene_is_a_pin_where_it_shows_none_behind_a_box_and_in_the_badge_once_its_node_is_gone()
     {
        use bevy::math::Affine3A;
        use bevy::prelude::{Cuboid, Mesh};

        use crate::picks::{PickMesh, Picking, Sides, Surface};

        let dir = TestDir::new("shown-scene-pins");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // A box of 1 metre at the origin, its node `crate`, seen level from +z.
        let scene = item(serde_json::json!({
            "id": "view",
            "content": {"kind": "scene", "size": [320, 200], "models": {},
                "bounds": [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]],
                "camera": {"yaw": 0, "pitch": 0, "distance": 5, "target": [0, 0, 0]},
                "nodes": [{"id": "crate", "box": [1, 1, 1]}]},
        }));
        let picking = Picking {
            ground: None,
            surfaces: vec![Surface {
                mesh: Arc::new(PickMesh::of(&Mesh::from(Cuboid::new(1.0, 1.0, 1.0))).unwrap()),
                to_scene: Affine3A::IDENTITY,
                node: Some(0),
                mesh_name: None,
                sides: Sides::Front,
            }],
            nodes: vec![(Id::new("crate").unwrap(), Affine3A::IDENTITY)],
        };
        let link = crate::views::Link::default();
        let key = ViewKey {
            session: Id::new("s1").unwrap(),
            board: Id::new("plan").unwrap(),
            item: Id::new("view").unwrap(),
        };
        crate::views::show_ready(&link, key, &scene.content, picking);
        let mut passes = Passes::new(store.clone());
        let (wake, _wakes) = mpsc::channel();
        passes.loader = Loader::start(store, Waker::Headless(wake))
            .unwrap()
            .with_views(link);
        passes
            .shown
            .on_board(&Id::new("s1").unwrap(), &Id::new("plan").unwrap());
        let at = |number: u64, at: [f64; 3], node: Option<&str>| Note {
            at: Some(at),
            node: node.map(|node| Id::new(node).unwrap()),
            ..note(number, "view", None, "here")
        };
        passes.notes = vec![
            // On the box's front face: a pin at the middle of the view.
            at(1, [0.0, 0.0, 0.5], Some("crate")),
            // On its back face, behind it: no pin, and not in the badge.
            at(2, [0.0, 0.0, -0.5], Some("crate")),
            // In a node the scene has no more: in the badge.
            at(3, [0.0, 0.0, 0.5], Some("gone")),
            // On the scene as a whole: in the badge.
            note(4, "view", None, "all of it"),
            // At a point past what the GPU's numbers hold, which no place of the scene stands at: in the badge.
            at(5, [1e39, 0.0, 0.0], None),
        ];

        let (shapes, places) = passes.pass(&[scene], egui::vec2(800.0, 600.0), FRAME, Vec::new());
        let (accent, _) = passes.colours();

        let item = places[&Id::new("view").unwrap()].rect;
        let pins = discs(&shapes, accent);
        assert_eq!(pins.len(), 1, "{pins:?}");
        let view = pins[0].2;
        assert!(
            view.size() == egui::vec2(320.0, 200.0) && item.contains_rect(view),
            "cut at the view's edges: {view:?} in {item:?}"
        );
        assert!((pins[0].0 - view.center()).length() < 0.01, "{pins:?}");
        let words: Vec<String> = words_drawn(&shapes)
            .into_iter()
            .map(|(galley, _, _)| galley.text().to_owned())
            .filter(|text| text.parse::<u64>().is_ok() || text.contains("note"))
            .collect();
        assert_eq!(
            words,
            ["1", "3 notes"],
            "the pin's number, and the badge of the other three"
        );
        // The badge sits beside the top right of what the item drew, the view, and not at the far end of its place,
        // which spans the board.
        let badges = filled(&shapes, accent);
        assert_eq!(badges.len(), 1, "{badges:?}");
        assert!(item.width() > 2.0 * view.width(), "{item:?}");
        let gap = badge_gap(&passes.ctx.global_style().visuals);
        assert!(
            (badges[0].left() - (view.right() + gap)).abs() < 0.1
                && (badges[0].top() - (item.top() + 1.0)).abs() < 0.01,
            "{:?} beside the top right of the view {view:?}, from the top of {item:?}",
            badges[0]
        );
    }

    #[test]
    fn a_badge_goes_beside_what_an_item_drew_where_it_may_and_its_place_has_room_and_else_over_its_corner()
     {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let place = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(400.0, 100.0));
        let drawn = egui::Rect::from_min_size(place.min, egui::vec2(200.0, 80.0));
        let narrow = egui::Rect::from_min_size(egui::pos2(10.0, 200.0), egui::vec2(20.0, 100.0));
        let (mut badges, mut gap, mut accent) = (Vec::new(), 0.0, egui::Color32::TRANSPARENT);
        let mut output = egui::Context::default().run_ui(input, |ui| {
            let at = |drawn, place, beside| Badge {
                drawn,
                place,
                beside,
                mark: false,
            };
            let marked = |beside| Badge {
                mark: true,
                ..at(drawn, place, beside)
            };
            badges = vec![
                draw_badge(ui, at(drawn, place, true), 2),
                draw_badge(ui, at(drawn, place, false), 2),
                draw_badge(ui, at(place, place, true), 2),
                draw_badge(ui, at(narrow, narrow, true), 2),
                draw_badge(ui, marked(false), 2),
                draw_badge(ui, marked(true), 2),
            ];
            gap = badge_gap(ui.visuals());
            accent = ui.visuals().selection.stroke.color;
        });
        output.textures_delta.clear();

        assert_eq!(
            filled(&output.shapes, accent),
            badges,
            "drawn where given back"
        );
        let size = badges[0].size();
        assert!(
            badges.iter().all(|badge| badge.size() == size),
            "{badges:?}"
        );
        let near = |at: egui::Pos2, to: egui::Pos2| (at - to).length() < 0.01;
        // Beside what the item drew, where its place has the room, from the top of the place.
        assert!(
            near(
                badges[0].min,
                egui::pos2(drawn.right() + gap, place.top() + 1.0)
            ),
            "{badges:?}"
        );
        // Over the corner of what it drew where it may not go beside it, as on an item drawn within its clip edges,
        // and where its place leaves no room beside it, as on an item that fills its place.
        assert!(
            near(
                badges[1].right_top(),
                egui::pos2(drawn.right() - 1.0, place.top() + 1.0)
            ),
            "{badges:?}"
        );
        assert!(
            near(
                badges[2].right_top(),
                egui::pos2(place.right() - 1.0, place.top() + 1.0)
            ),
            "{badges:?}"
        );
        // And never further left than the place begins, in one narrower than the badge.
        assert!(size.x > narrow.width(), "{size:?}");
        assert!(
            near(badges[3].min, egui::pos2(narrow.left(), narrow.top() + 1.0)),
            "{badges:?}"
        );
        // Where the mark of an untitled item's latest send goes on that corner, the badge over it keeps the mark's room
        // left of it, and the badge beside it stands where it does, past the mark (canvas #63).
        let ring = crate::heard::on_corner(drawn);
        let (left_of_ring, right_of_ring) = (
            ring.x - crate::heard::MARK_RADIUS,
            ring.x + crate::heard::MARK_RADIUS,
        );
        assert!(
            near(
                badges[4].right_top(),
                egui::pos2(
                    drawn.right() - 1.0 - crate::heard::MARK_ROOM,
                    place.top() + 1.0
                )
            ),
            "{badges:?}"
        );
        assert!(badges[4].right() < left_of_ring, "{badges:?} {ring:?}");
        assert_eq!(badges[5], badges[0]);
        assert!(badges[5].left() > right_of_ring, "{badges:?} {ring:?}");
    }

    #[test]
    fn a_content_that_cannot_be_shown_says_why_on_its_patch_in_no_room_and_gives_back_the_words_a_small_patch_cuts()
     {
        let failed = Entry::Failed {
            why: "one of the model's images, a PNG, does not decode; the canvas's log says why"
                .to_owned(),
            at: Instant::now(),
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let large = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(640.0, 420.0));
        let small = egui::Rect::from_min_size(egui::pos2(10.0, 460.0), egui::vec2(60.0, 30.0));
        let (mut given, mut moved) = ((None, None), egui::Vec2::ZERO);
        let mut output = egui::Context::default().run_ui(input, |ui| {
            let before = ui.cursor().min;
            given = (
                draw_image(ui, &failed, large),
                draw_image(ui, &failed, small),
            );
            moved = ui.cursor().min - before;
        });
        output.textures_delta.clear();

        assert_eq!(
            moved,
            egui::Vec2::ZERO,
            "the words take no room after the patch"
        );
        let words = words_drawn(&output.shapes);
        assert_eq!(words.len(), 2, "{words:?}");
        let said = "this content cannot be shown: one of the model's images, a PNG, does not decode; the canvas's \
                    log says why";
        // On the large patch, from its top left, wrapped to its width, whole.
        let (galley, at, clip) = &words[0];
        assert_eq!(galley.text(), said);
        assert_eq!(*at, large.min + FAILED_PAD);
        assert!(
            large.contains_rect(egui::Rect::from_min_size(*at, galley.size())),
            "{:?} at {at:?} on {large:?}",
            galley.size()
        );
        assert_eq!(*clip, large);
        assert_eq!(given.0, None, "the large patch holds its words whole");
        // On the small one, cut at its edges, and given back whole for the pointer over it.
        let (galley, at, clip) = &words[1];
        assert_eq!(*at, small.min + FAILED_PAD);
        assert!(galley.size().y > small.height(), "{:?}", galley.size());
        assert_eq!(*clip, small);
        assert_eq!(given.1.as_deref(), Some(said));
    }

    #[test]
    fn the_pointer_over_a_pin_shows_its_notes_words_before_a_marks_and_over_a_badge_those_of_its_notes()
     {
        let dir = TestDir::new("shown-note-tooltips");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let photo = photo(
            &store,
            "photo",
            [300, 150],
            serde_json::json!([{"at": [20, 20], "size": [60, 40], "label": "the crack"}]),
        );
        let items = [photo];
        let mut passes = Passes::new(store);
        let mut by_person = note(1, "photo", Some([50, 40]), "Less shine here.");
        by_person.by = crate::boards::Source::Person;
        passes.notes = vec![
            by_person,
            note(2, "photo", Some([50, 40]), "Toned it down."),
            note(3, "photo", None, "The whole picture is dark."),
        ];
        let size = egui::vec2(800.0, 700.0);
        let (shapes, places) = passes.ready(&items, size);
        let image = image_place(
            &places[&Id::new("photo").unwrap()],
            egui::vec2(300.0, 150.0),
        );
        let (accent, _) = passes.colours();
        let badge = filled(&shapes, accent)[0];
        let mut rest_at = |spot: egui::Pos2| -> Vec<String> {
            passes.pass(&items, size, FRAME, vec![egui::Event::PointerMoved(spot)]);
            passes.pass(&items, size, 1.0, Vec::new());
            let (shapes, _) = passes.pass(&items, size, FRAME, Vec::new());
            words_drawn(&shapes)
                .into_iter()
                .map(|(galley, _, _)| galley.text().to_owned())
                .filter(|text| text.contains('\n') || text.contains(": "))
                .collect()
        };

        let over_pin = rest_at(image.min + egui::vec2(50.5, 40.5));
        let over_badge = rest_at(badge.center());

        assert_eq!(
            over_pin,
            ["You: Less shine here.\nAgent: Toned it down.\nthe crack"]
        );
        assert_eq!(over_badge, ["Agent: The whole picture is dark."]);
    }

    #[test]
    fn the_badges_of_items_in_layers_are_drawn_over_every_layer_and_two_that_would_cover_each_other_stand_side_by_side()
     {
        let dir = TestDir::new("shown-layer-badges");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str, words: &[u8]| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                words,
            )
        };
        let items = [
            text("below", b"the lower layer"),
            text("above", b"the upper layer"),
        ];
        let mut passes = Passes::new(store);
        passes.layout = Some(
            serde_json::from_value(
                serde_json::json!({"layers": [{"item": "below"}, {"item": "above"}]}),
            )
            .unwrap(),
        );
        let size = egui::vec2(800.0, 600.0);
        let (accent, _) = passes.colours();
        // With `notes`, where the upper layer's words are among the shapes drawn, and each badge, with where it is.
        let mut badges_with = |notes: Vec<Note>| -> (usize, Vec<(usize, egui::Rect)>) {
            passes.notes = notes;
            let (shapes, _) = passes.ready(&items, size);
            let upper_words = shapes
                .iter()
                .position(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == "the upper layer")
                })
                .expect("the upper layer's words");
            let badges = shapes
                .iter()
                .enumerate()
                .filter_map(|(index, clipped)| match &clipped.shape {
                    egui::Shape::Rect(rect) if rect.fill == accent => Some((index, rect.rect)),
                    _ => None,
                })
                .collect();
            (upper_words, badges)
        };

        let (upper_words, lower_alone) = badges_with(vec![note(1, "below", None, "Under.")]);
        let (_, upper_alone) = badges_with(vec![note(2, "above", None, "Over.")]);
        let (_, both) = badges_with(vec![
            note(1, "below", None, "Under."),
            note(2, "above", None, "Over."),
        ]);

        // The lower layer's badge is drawn after the upper layer, so that nothing of it covers the badge.
        assert_eq!((lower_alone.len(), upper_alone.len()), (1, 1));
        assert!(
            lower_alone[0].0 > upper_words,
            "the badge at {} is drawn after the upper layer's words at {upper_words}",
            lower_alone[0].0
        );
        // Each alone, the two badges would stand on one another; together, the upper layer's stays where its own is,
        // and the lower layer's stands beside it, further out, on its line.
        let (lower_own, upper_own) = (lower_alone[0].1, upper_alone[0].1);
        assert!(
            lower_own.intersects(upper_own),
            "{lower_own:?} {upper_own:?}"
        );
        let rects: Vec<egui::Rect> = both.iter().map(|(_, rect)| *rect).collect();
        assert_eq!(rects.len(), 2, "{rects:?}");
        assert!(rects.contains(&upper_own), "{rects:?}, {upper_own:?}");
        let lower = *rects.iter().find(|rect| **rect != upper_own).unwrap();
        assert!(!lower.intersects(upper_own), "{lower:?} {upper_own:?}");
        assert_eq!(lower.top(), upper_own.top());
        assert!(
            (lower.left() - upper_own.right() - BADGE_SIDE).abs() < 0.01,
            "{lower:?} just right of {upper_own:?}"
        );
    }

    #[test]
    fn the_badges_of_layers_cut_at_their_edges_stand_side_by_side_inward_and_one_cut_away_leaves_its_spot()
     {
        let dir = TestDir::new("shown-clipped-layer-badges");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // Each within a clip edge, so that its badge goes over its box's corner: the lower layer within a left edge at
        // 0, which leaves it whole, the upper one within a top edge the test moves.
        let clipped = |id: &str, words: &[u8], edge: &str| {
            let mut item = held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                words,
            );
            item.live =
                serde_json::from_value(serde_json::json!({ edge: {"value": edge} })).unwrap();
            item
        };
        let items = [
            clipped("below", b"the lower layer", "clip_left"),
            clipped("above", b"the upper layer", "clip_top"),
        ];
        let mut passes = Passes::new(store);
        passes.layout = Some(
            serde_json::from_value(
                serde_json::json!({"layers": [{"item": "below"}, {"item": "above"}]}),
            )
            .unwrap(),
        );
        let size = egui::vec2(800.0, 600.0);
        let (accent, _) = passes.colours();
        // The badges in sight with `notes`, the upper layer cut from its top at `wipe`, in the order drawn.
        let mut badges_with = |notes: Vec<Note>, wipe: f64| -> Vec<egui::Rect> {
            passes.notes = notes;
            passes.values =
                serde_json::from_value(serde_json::json!({"clip_left": 0, "clip_top": wipe}))
                    .unwrap();
            passes.ready(&items, size);
            // The edges cut at the box of the pass before: one pass more, after the box settled.
            let (shapes, _) = passes.pass(&items, size, FRAME, Vec::new());
            shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == accent
                            && rect.rect.intersect(clipped.clip_rect).is_positive() =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect()
        };

        let lower_own = badges_with(vec![note(1, "below", None, "Under.")], 0.0);
        let upper_own = badges_with(vec![note(2, "above", None, "Over.")], 0.0);
        let both = vec![
            note(1, "below", None, "Under."),
            note(2, "above", None, "Over."),
        ];
        let whole = badges_with(both.clone(), 0.0);
        let cut_away = badges_with(both, 1.0);

        // Over the corner, the two would stand on one another; the lower layer's goes further in, beside the other.
        assert_eq!((lower_own.len(), upper_own.len()), (1, 1));
        let (lower_own, upper_own) = (lower_own[0], upper_own[0]);
        assert!(
            lower_own.intersects(upper_own),
            "{lower_own:?} {upper_own:?}"
        );
        assert_eq!(whole.len(), 2, "{whole:?}");
        assert!(whole.contains(&upper_own), "{whole:?}, {upper_own:?}");
        let lower = *whole.iter().find(|rect| **rect != upper_own).unwrap();
        assert_eq!(lower.top(), upper_own.top());
        assert!(
            (upper_own.left() - lower.right() - BADGE_SIDE).abs() < 0.01,
            "{lower:?} just left of {upper_own:?}"
        );
        // The upper layer cut away whole, its badge with it: the lower layer's stands where its own is.
        assert_eq!(cut_away, [lower_own]);
    }

    #[test]
    fn the_badge_of_an_item_in_layers_fades_with_it_and_takes_no_click_while_it_leaves() {
        let dir = TestDir::new("shown-fading-layer-badge");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str, words: &[u8]| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                words,
            )
        };
        let mut above = text("above", b"the upper layer");
        above.live = serde_json::from_value(serde_json::json!({"shown": {"value": "on"}})).unwrap();
        let items = [text("below", b"the lower layer"), above];
        let mut passes = Passes::new(store);
        passes.layout = Some(
            serde_json::from_value(
                serde_json::json!({"layers": [{"item": "below"}, {"item": "above"}]}),
            )
            .unwrap(),
        );
        // A fade of ten seconds, which the passes below fall well within.
        passes.transitions = serde_json::from_value(
            serde_json::json!([{"item": "above", "property": "shown", "secs": 10}]),
        )
        .unwrap();
        passes.notes = vec![note(1, "above", None, "Over.")];
        let set_on = |passes: &mut Passes, on: bool| {
            passes.values = serde_json::from_value(serde_json::json!({"on": on})).unwrap();
        };
        let size = egui::vec2(800.0, 600.0);
        let (accent, _) = passes.colours();
        set_on(&mut passes, true);
        let (shapes, _) = passes.ready(&items, size);
        let badge = filled(&shapes, accent);
        assert_eq!(badge.len(), 1, "{badge:?}");
        let badge = badge[0];

        // Halfway through its fade out, the badge is as faint as the item, and a click on it picks nothing.
        set_on(&mut passes, false);
        passes.pass(&items, size, FRAME, Vec::new());
        let (shapes, _) = passes.pass(&items, size, 5.0, Vec::new());
        let fill = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.rect == badge => Some(rect.fill),
                _ => None,
            })
            .expect("the badge, fading");
        assert!(
            fill.a() < accent.a() && fill.a() > 0,
            "{fill:?}, fainter than {accent:?}"
        );
        let press = |pressed| egui::Event::PointerButton {
            pos: badge.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut picked = Vec::new();
        for event in [
            egui::Event::PointerMoved(badge.center()),
            press(true),
            press(false),
        ] {
            passes.pass(&items, size, FRAME, vec![event]);
            picked.push(passes.picked.clone());
        }
        assert_eq!(picked, [None, None, None]);
    }

    #[test]
    fn in_layers_too_narrow_for_two_badges_side_by_side_the_lower_layers_stands_under_the_other() {
        let dir = TestDir::new("shown-narrow-layer-badges");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str, words: &[u8]| {
            held(
                &store,
                id,
                |hash, size| HeldContent::Text { hash, size },
                words,
            )
        };
        let items = [text("below", b"lower"), text("above", b"upper")];
        let mut passes = Passes::new(store);
        passes.layout = Some(
            serde_json::from_value(serde_json::json!({"layers": [
                {"item": "below", "size": [64, 90]},
                {"item": "above", "size": [64, 90]}
            ]}))
            .unwrap(),
        );
        passes.notes = vec![
            note(1, "below", None, "Under."),
            note(2, "above", None, "Over."),
        ];
        let size = egui::vec2(800.0, 600.0);
        let (accent, _) = passes.colours();
        let (shapes, places) = passes.ready(&items, size);
        let mut badges = filled(&shapes, accent);
        badges.sort_by(|one, other| one.top().total_cmp(&other.top()));

        // Side by side, the lower layer's would leave the layers' 64 points; it stands under the other, in sight.
        let layer = places[&Id::new("above").unwrap()].rect;
        assert_eq!(badges.len(), 2, "{badges:?}");
        let (upper, lower) = (badges[0], badges[1]);
        assert!(
            (lower.top() - upper.bottom() - BADGE_SIDE).abs() < 0.01,
            "{lower:?} under {upper:?}"
        );
        assert!(
            lower.x_range().intersects(upper.x_range()),
            "{lower:?} {upper:?}"
        );
        assert!(
            layer.contains_rect(upper) && layer.contains_rect(lower),
            "{badges:?} in {layer:?}"
        );
    }

    #[test]
    fn a_live_mark_frames_the_item_while_it_gives_true_in_place_of_its_own_and_not_when_it_gives_no_value()
     {
        let v = |name: &str| serde_json::json!({"value": name});
        let items = [
            item(serde_json::json!({
                "id": "a", "mark": true,
                "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 3},
                "live": {"mark": {"eq": [v("picked"), "a"]}},
            })),
            item(serde_json::json!({
                "id": "b",
                "content": {"kind": "button", "label": "B", "value": "count"},
                "live": {"mark": {"eq": [v("picked"), "b"]}},
            })),
        ];
        let framed = |values: serde_json::Value| -> Vec<&'static str> {
            let (shapes, visuals, drawn) = drawn_laid_out(&items, None, values);
            let frames = stroked(&shapes, visuals.selection.stroke.color, 2.0);
            ["a", "b"]
                .into_iter()
                .filter(|name| {
                    let id = Id::new(*name).unwrap();
                    let place = drawn.items[&id].rect;
                    // What the item drew: b its button, a its words.
                    let what: Vec<egui::Rect> = if *name == "b" {
                        vec![drawn.places[&id].rect]
                    } else {
                        shapes
                            .iter()
                            .filter_map(|clipped| match &clipped.shape {
                                egui::Shape::Text(text)
                                    if place.contains_rect(text.visual_bounding_rect()) =>
                                {
                                    Some(text.visual_bounding_rect())
                                }
                                _ => None,
                            })
                            .collect()
                    };
                    assert!(!what.is_empty(), "{name} drew nothing to frame");
                    // A frame round what the item drew, within its place but for the frame's own room.
                    frames.iter().any(|(frame, _)| {
                        place.expand2(egui::vec2(3.0, 2.0)).contains_rect(*frame)
                            && (frame.top() - place.top() - 4.0).abs() < 0.01
                            && what.iter().all(|what| frame.contains_rect(*what))
                    })
                })
                .collect()
        };

        assert_eq!(
            framed(serde_json::json!({"picked": "b", "count": 0})),
            ["b"]
        );
        assert_eq!(
            framed(serde_json::json!({"picked": "a", "count": 0})),
            ["a"]
        );
        assert!(
            framed(serde_json::json!({"picked": "c", "count": 0})).is_empty(),
            "false in place of `a`'s own mark"
        );
        assert!(
            framed(serde_json::json!({"count": 0})).is_empty(),
            "a value the board lacks gives none, which frames nothing"
        );
    }

    #[test]
    fn an_item_is_drawn_only_within_its_clip_edges_title_caption_and_frame_too_and_nothing_where_they_cross()
     {
        let button = |live: serde_json::Value| {
            item(serde_json::json!({
                "id": "go", "title": "A title above", "caption": "and a caption below", "mark": true,
                "content": {"kind": "button", "label": "The button's own words", "value": "count"},
                "live": live,
            }))
        };
        let values = serde_json::json!({"count": 0, "top": 0.25});
        let (whole, visuals, _) =
            drawn_laid_out(&[button(serde_json::json!({}))], None, values.clone());
        // The box, the rect the frame goes round, off it by the frame's own room.
        let frames = stroked(&whole, visuals.selection.stroke.color, 2.0);
        assert_eq!(frames.len(), 1, "{frames:?}");
        let frame = frames[0].0;
        let bounds = egui::Rect::from_min_max(
            egui::pos2(frame.left() + FRAME_OFF.x, frame.top() - 4.0),
            frame.max - FRAME_OFF,
        );
        // The clips of the shapes the item draws with `live`: the same shapes as drawn whole, each cut.
        let cut = |live: serde_json::Value| -> Vec<egui::Rect> {
            let (shapes, _, _) = drawn_laid_out(&[button(live.clone())], None, values.clone());
            assert_eq!(shapes.len(), whole.len(), "{live}");
            shapes
                .iter()
                .zip(&whole)
                .map(|(cut, whole)| {
                    assert_eq!(cut.shape, whole.shape, "{live}: drawn as it is whole");
                    cut.clip_rect
                })
                .collect()
        };
        let edges = |left: f32, top: f32, right: f32, bottom: f32| {
            let clip = Clip {
                left,
                top,
                right,
                bottom,
            };
            whole
                .iter()
                .map(|shape| shape.clip_rect.intersect(clip.of(bounds)))
                .collect::<Vec<_>>()
        };
        let drawn = |clips: &[egui::Rect]| clips.iter().filter(|clip| clip.is_positive()).count();

        // Clipped at 0.5 on the right: its left half, title, words, caption and frame alike.
        let left_half = cut(serde_json::json!({"clip_right": 0.5}));
        assert_eq!(left_half, edges(0.0, 0.0, 0.5, 1.0));
        assert!(
            left_half
                .iter()
                .all(|clip| clip.right() <= bounds.center().x + 0.01),
            "{left_half:?} past {bounds:?}"
        );
        assert_eq!(drawn(&left_half), whole.len(), "every shape shows a part");
        // By a value: from a quarter down.
        assert_eq!(
            cut(serde_json::json!({"clip_top": {"value": "top"}})),
            edges(0.0, 0.25, 1.0, 1.0)
        );
        // At 0 and 1, past them, or with no value, the box's own edges cut nothing, the frame off the box neither.
        let clips: Vec<egui::Rect> = whole.iter().map(|shape| shape.clip_rect).collect();
        for live in [
            serde_json::json!({"clip_left": 0, "clip_right": 1}),
            serde_json::json!({"clip_left": -3, "clip_top": -1, "clip_right": 7, "clip_bottom": 2}),
            serde_json::json!({"clip_left": {"value": "lost"}}),
        ] {
            assert_eq!(cut(live.clone()), clips, "{live}: whole");
        }
        // A left edge at the right one, or past it, draws nothing; so does a top past the bottom.
        for live in [
            serde_json::json!({"clip_left": 1}),
            serde_json::json!({"clip_left": 0.7, "clip_right": 0.3}),
            serde_json::json!({"clip_top": 0.9, "clip_bottom": {"value": "top"}}),
        ] {
            assert_eq!(drawn(&cut(live.clone())), 0, "{live}: nothing");
        }
    }

    #[test]
    fn a_click_on_the_part_of_an_item_its_clip_edges_cut_away_reaches_the_item_under_it_in_layers()
    {
        let dir = TestDir::new("shown-clip-click");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let pick = |id: &str, live: serde_json::Value| {
            item(serde_json::json!({
                "id": id, "content": {"kind": "button", "label": "Pick this one, please"},
                "do": [{"send": "picked"}], "live": live,
            }))
        };
        let items = [
            pick("under", serde_json::json!({})),
            pick("over", serde_json::json!({"clip_left": {"value": "wipe"}})),
        ];
        let layout: Node = serde_json::from_value(
            serde_json::json!({"layers": [{"item": "under"}, {"item": "over"}]}),
        )
        .unwrap();
        let values: State = serde_json::from_value(serde_json::json!({"wipe": 0.5})).unwrap();
        let ctx = egui::Context::default();
        let mut shown = Shown::default();
        let mut time = 0.0;
        // One pass with `events`: the items whose `do` it ran, and where `over` was drawn.
        let mut pass = |events: Vec<egui::Event>| -> (Vec<String>, egui::Rect) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(time),
                events,
                ..egui::RawInput::default()
            };
            time += 1.0 / 60.0;
            let mut drawn = None;
            ctx.run_ui(input, |ui| {
                let mut controls = Controls::live(&values, egui::Id::new("bench"));
                shown.draw(ui, &items, Some(&layout), &loader, &mut controls);
                drawn = Some(controls.finish());
            })
            .drop_without_applying_deltas();
            let drawn = drawn.unwrap();
            let ran = drawn
                .runs
                .iter()
                .filter_map(|run| match &run.trigger {
                    crate::actions::Trigger::Item { item, .. } => Some(item.to_string()),
                    _ => None,
                })
                .collect();
            (ran, drawn.places[&Id::new("over").unwrap()].rect)
        };
        // The first pass draws the box; the next takes the pointer within its edges.
        pass(Vec::new());
        let (_, button) = pass(Vec::new());
        let mut click = |at: egui::Pos2| -> Vec<String> {
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let mut ran = pass(vec![egui::Event::PointerMoved(at)]).0;
            ran.extend(pass(vec![press(true)]).0);
            ran.extend(pass(vec![press(false)]).0);
            ran.extend(pass(vec![egui::Event::PointerGone]).0);
            ran
        };

        let y = button.center().y;
        assert_eq!(
            click(egui::pos2(button.left() + button.width() * 0.25, y)),
            ["under"],
            "the cut-away left of `over`: `under` takes it"
        );
        assert_eq!(
            click(egui::pos2(button.left() + button.width() * 0.75, y)),
            ["over"],
            "the right of `over`, which shows"
        );
    }

    #[test]
    fn a_clipped_item_fading_out_keeps_no_click_from_what_lies_under_the_part_its_edges_cut_away() {
        let dir = TestDir::new("shown-clip-leaving");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let pick = |id: &str, live: serde_json::Value| {
            item(serde_json::json!({
                "id": id, "content": {"kind": "button", "label": "Pick this one, please"},
                "do": [{"send": "picked"}], "live": live,
            }))
        };
        let items = [
            pick("under", serde_json::json!({})),
            pick(
                "over",
                serde_json::json!({"clip_left": {"value": "wipe"}, "shown": {"value": "on"}}),
            ),
        ];
        let layout: Node = serde_json::from_value(
            serde_json::json!({"layers": [{"item": "under"}, {"item": "over"}]}),
        )
        .unwrap();
        // A fade of ten seconds, which the clicks below fall well within.
        let transitions: Vec<symbios_canvas_protocol::track::Transition> = serde_json::from_value(
            serde_json::json!([{"item": "over", "property": "shown", "secs": 10}]),
        )
        .unwrap();
        let shown_values: State =
            serde_json::from_value(serde_json::json!({"wipe": 0.5, "on": true})).unwrap();
        let hidden_values: State =
            serde_json::from_value(serde_json::json!({"wipe": 0.5, "on": false})).unwrap();
        let ctx = egui::Context::default();
        let mut shown = Shown::default();
        let mut time = 0.0;
        // One pass with `events` and `values`: the items whose `do` it ran, and where `under` was drawn.
        let mut pass = |events: Vec<egui::Event>, values: &State| -> (Vec<String>, egui::Rect) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(time),
                events,
                ..egui::RawInput::default()
            };
            let now = time;
            time += 1.0 / 60.0;
            let mut drawn = None;
            ctx.run_ui(input, |ui| {
                let mut controls = Controls::live(values, egui::Id::new("bench"))
                    .with_transitions(&transitions, now);
                shown.draw(ui, &items, Some(&layout), &loader, &mut controls);
                drawn = Some(controls.finish());
            })
            .drop_without_applying_deltas();
            let drawn = drawn.unwrap();
            let ran = drawn
                .runs
                .iter()
                .filter_map(|run| match &run.trigger {
                    crate::actions::Trigger::Item { item, .. } => Some(item.to_string()),
                    _ => None,
                })
                .collect();
            (ran, drawn.places[&Id::new("under").unwrap()].rect)
        };
        pass(Vec::new(), &shown_values);
        let (_, button) = pass(Vec::new(), &shown_values);
        // Hidden: it starts to fade out, over `under`, cut at the middle of its box.
        pass(Vec::new(), &hidden_values);
        let mut click = |at: egui::Pos2| -> Vec<String> {
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let mut ran = pass(vec![egui::Event::PointerMoved(at)], &hidden_values).0;
            ran.extend(pass(vec![press(true)], &hidden_values).0);
            ran.extend(pass(vec![press(false)], &hidden_values).0);
            ran.extend(pass(vec![egui::Event::PointerGone], &hidden_values).0);
            ran
        };

        let y = button.center().y;
        assert_eq!(
            click(egui::pos2(button.left() + button.width() * 0.25, y)),
            ["under"],
            "the part of `over` its edges cut away covers nothing as it fades"
        );
        assert_eq!(
            click(egui::pos2(button.left() + button.width() * 0.75, y)),
            Vec::<String>::new(),
            "the part that shows, fading, takes the click and runs nothing"
        );
    }

    #[test]
    fn a_node_its_shown_hides_draws_nothing_nor_its_items_and_takes_no_cell_of_its_row() {
        let items = buttons(&names("b", 4));
        let layout = serde_json::json!({"column": [
            {"item": "b0"},
            {"row": [{"item": "b1"}, {"item": "b2", "live": {"shown": {"value": "wide"}}}]},
            {"column": [{"item": "b3"}], "live": {"shown": {"not": {"value": "wide"}}}},
        ]});

        let (_, wide) = drawn_live(
            &items,
            Some(layout.clone()),
            serde_json::json!({"wide": true, "presses": 0}),
        );
        let (_, narrow) = drawn_live(
            &items,
            Some(layout),
            serde_json::json!({"wide": false, "presses": 0}),
        );

        let ids = |drawn: &crate::controls::Drawn| {
            let mut ids: Vec<&str> = drawn.items.keys().map(Id::as_str).collect();
            ids.sort_unstable();
            ids.into_iter().map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(ids(&wide), ["b0", "b1", "b2"]);
        assert_eq!(
            wide.hidden.iter().map(Id::as_str).collect::<Vec<_>>(),
            ["b3"]
        );
        assert_eq!(ids(&narrow), ["b0", "b1", "b3"]);
        assert_eq!(
            narrow.hidden.iter().map(Id::as_str).collect::<Vec<_>>(),
            ["b2"]
        );
        let b1 = |drawn: &crate::controls::Drawn| drawn.items[&Id::new("b1").unwrap()].rect.width();
        assert!(
            b1(&narrow) > b1(&wide) * 1.9,
            "alone in its row, `b1` takes the whole width: {} and {}",
            b1(&narrow),
            b1(&wide)
        );
    }

    #[test]
    fn a_shown_or_an_enabled_that_gives_no_value_holds_as_false_does() {
        let v = |name: &str| serde_json::json!({"value": name});
        // Past the 65,536 bytes of a text value: no value.
        let long = serde_json::json!({"format": ["{}{}", v("long"), v("long")]});
        let button = |id: &str, live: serde_json::Value| {
            item(serde_json::json!({
                "id": id, "content": {"kind": "button", "label": id, "value": "count"}, "live": live,
            }))
        };
        let items = [
            item(serde_json::json!({
                "id": "note",
                "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 3},
                "live": {"shown": {"eq": [long, ""]}},
            })),
            // The board the critic confirmed: a sum past the largest number is that number, past the budget.
            button(
                "buy",
                serde_json::json!({"enabled": {"le": [{"add": [v("a"), v("b")]}, v("budget")]}}),
            ),
            button("send", serde_json::json!({"enabled": {"ne": [long, ""]}})),
            button("inner", serde_json::json!({})),
        ];
        let layout = serde_json::json!({"column": [
            {"item": "note"}, {"item": "buy"}, {"item": "send"},
            {"column": [{"item": "inner"}], "live": {"shown": {"ne": [long, "x"]}}},
        ]});

        let (texts, drawn) = drawn_live(
            &items,
            Some(layout),
            serde_json::json!({
                "long": "w".repeat(40_000), "count": 0, "a": 1e308, "b": 1e308, "budget": 1e308,
            }),
        );

        let sorted = |ids: &HashSet<Id>| {
            let mut ids: Vec<String> = ids.iter().map(Id::to_string).collect();
            ids.sort_unstable();
            ids
        };
        assert_eq!(sorted(&drawn.hidden), ["inner", "note"]);
        assert_eq!(sorted(&drawn.disabled), ["buy", "send"]);
        assert_eq!(
            sorted(&drawn.no_value),
            ["inner", "note", "send"],
            "`buy` gives false"
        );
        assert!(!texts.iter().any(|text| text == "inner"), "{texts:?}");
        assert!(drawn.places.contains_key(&Id::new("send").unwrap()));
    }

    #[test]
    fn an_items_live_markdown_keeps_one_entry_however_often_its_text_changes() {
        let dir = TestDir::new("shown-live-markdown");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let doc = item(serde_json::json!({
            "id": "doc",
            "content": {"kind": "markdown", "hash": "00000000000000000000000000000000", "size": 3},
            "live": {"markdown": {"format": ["# Count {}", {"value": "count"}]}},
        }));
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let draw = |shown: &mut Shown, items: &[HeldItem], count: u32| {
            let values: State =
                serde_json::from_value(serde_json::json!({ "count": count })).unwrap();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let mut controls = Controls::still(&values);
                shown.draw(ui, items, None, &loader, &mut controls);
            });
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<String>>()
        };

        for count in 0..200 {
            let texts = draw(&mut shown, std::slice::from_ref(&doc), count);
            assert!(
                texts.iter().any(|text| *text == format!("Count {count}")),
                "{texts:?}"
            );
            assert_eq!(shown.live.len(), 1, "one entry for the item");
        }
        // An item no longer drawn lets its entry go, as before.
        for _ in 0..=LIVE_KEPT_FRAMES {
            draw(&mut shown, &[], 0);
        }
        assert!(shown.live.is_empty());
    }

    /// A button on the number `presses` for each of `names`.
    fn buttons(names: &[String]) -> Vec<HeldItem> {
        names
            .iter()
            .map(|name| {
                serde_json::from_value(serde_json::json!({
                    "id": name,
                    "content": {"kind": "button", "label": name, "value": "presses"}
                }))
                .unwrap()
            })
            .collect()
    }

    fn names(prefix: &str, count: usize) -> Vec<String> {
        (0..count)
            .map(|number| format!("{prefix}{number}"))
            .collect()
    }

    /// Where each of `items` is drawn, laid out by `layout`, with the values `values`, in one run of egui on a
    /// screen 800 by 600 points, the whole of which is the board: given the screen's height, as the window gives a
    /// board whose layout holds a `scroll` node, when `filling`.
    fn places(
        items: &[HeldItem],
        layout: serde_json::Value,
        values: serde_json::Value,
        filling: bool,
    ) -> HashMap<Id, crate::controls::Place> {
        let dir = TestDir::new("shown-places");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (wake, _wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let layout: Node = serde_json::from_value(layout).unwrap();
        layout.check().unwrap();
        let values: State = serde_json::from_value(values).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut drawn = HashMap::new();
        let mut passes = 0;
        // One run, as the window's frame is one: a column that shares its height takes what it needs in another
        // pass of the same run.
        ctx.run_ui(input, |ui| {
            passes += 1;
            let mut controls = Controls::still(&values);
            if filling {
                let room = ui.available_height();
                shown.draw_filling(ui, items, &layout, room, &loader, &mut controls);
            } else {
                shown.draw(ui, items, Some(&layout), &loader, &mut controls);
            }
            drawn = controls.finish().items;
        })
        .textures_delta
        .clear();
        assert!(passes <= 2, "{passes} passes");
        drawn
    }

    #[test]
    fn a_pages_node_draws_the_page_its_value_says_the_first_below_0_and_the_last_past_the_end() {
        let items = buttons(&names("p", 3));
        let deck = serde_json::json!({
            "column": [{"pages": [{"item": "p0"}, {"item": "p1"}, {"item": "p2"}], "page": "slide"}]
        });

        let shown = |slide: f64| -> Vec<String> {
            let drawn = places(
                &items,
                deck.clone(),
                serde_json::json!({"slide": slide, "presses": 0}),
                false,
            );
            let mut drawn: Vec<String> = drawn.keys().map(|id| id.as_str().to_owned()).collect();
            drawn.sort();
            drawn
        };

        for (slide, page) in [
            (-1.0, "p0"),
            (0.0, "p0"),
            (1.0, "p1"),
            (1.5, "p1"),
            (2.0, "p2"),
            (2.999, "p2"),
            (3.0, "p2"),
            (40.0, "p2"),
        ] {
            assert_eq!(shown(slide), [page], "a value of {slide}");
        }
        // A value the board does not have, as a layout read back from disk could name, shows the first page.
        let drawn = places(&items, deck, serde_json::json!({"presses": 0}), false);
        assert_eq!(drawn.keys().map(Id::as_str).collect::<Vec<_>>(), ["p0"]);
    }

    #[test]
    fn a_scrolling_region_in_a_column_with_the_windows_height_takes_what_its_header_and_footer_leave()
     {
        let feed = names("f", 40);
        let mut items = buttons(&["head".to_owned()]);
        items.extend(buttons(&feed));
        items.extend(buttons(&["foot".to_owned()]));
        let layout = |feed: &[String]| {
            let posts: Vec<serde_json::Value> = feed
                .iter()
                .map(|name| serde_json::json!({"item": name}))
                .collect();
            serde_json::json!({"column": [{"item": "head"}, {"scroll": {"column": posts}}, {"item": "foot"}]})
        };
        let values = serde_json::json!({"presses": 0});

        let long = places(&items, layout(&feed), values.clone(), true);
        let few: Vec<HeldItem> = [0, 1, 2, items.len() - 1]
            .map(|index| items[index].clone())
            .to_vec();
        let short = places(&few, layout(&feed[..2]), values, true);

        for drawn in [&long, &short] {
            let (head, foot) = (
                drawn[&Id::new("head").unwrap()],
                drawn[&Id::new("foot").unwrap()],
            );
            assert_eq!(head.rect.top(), 0.0, "the header at the top: {head:?}");
            // The footer at the bottom, but for the spacing after it.
            assert!(
                foot.rect.bottom() <= 600.0 && foot.rect.bottom() > 600.0 - 12.0,
                "the footer at the bottom: {foot:?}"
            );
            assert_eq!(foot.seen, foot.rect, "the footer in sight");
        }
        let post = |name: &str| long[&Id::new(name).unwrap()];
        let foot = long[&Id::new("foot").unwrap()];
        assert_eq!(post("f0").seen, post("f0").rect, "the first post in sight");
        assert_eq!(
            post("f39").seen,
            egui::Rect::NOTHING,
            "the last post out of sight"
        );
        // The feed is cut above the footer: a post that starts in sight ends past the region.
        let cut = feed
            .iter()
            .map(|name| post(name))
            .find(|place| place.seen.is_positive() && place.seen != place.rect)
            .expect("one post is cut at the region's end");
        assert!(cut.seen.bottom() < foot.rect.top(), "{cut:?} {foot:?}");
    }

    #[test]
    fn a_row_that_holds_scrolling_regions_gives_each_cell_the_height_its_column_leaves_it() {
        let (left, right) = (names("a", 40), names("b", 40));
        let mut items = buttons(&["head".to_owned(), "side".to_owned(), "foot".to_owned()]);
        items.extend(buttons(&left));
        items.extend(buttons(&right));
        let feed = |feed: &[String]| {
            let posts: Vec<serde_json::Value> = feed
                .iter()
                .map(|name| serde_json::json!({"item": name}))
                .collect();
            serde_json::json!({"scroll": {"column": posts}})
        };
        let layout = serde_json::json!({"column": [
            {"item": "head"},
            {"row": [feed(&left), feed(&right), {"item": "side"}]},
            {"item": "foot"}
        ]});

        let drawn = places(&items, layout, serde_json::json!({"presses": 0}), true);

        let place = |name: &str| drawn[&Id::new(name).unwrap()];
        let (head, side, foot) = (place("head"), place("side"), place("foot"));
        assert_eq!(head.rect.top(), 0.0, "the header at the top: {head:?}");
        assert!(
            foot.rect.bottom() <= 600.0 && foot.rect.bottom() > 600.0 - 12.0,
            "the footer at the bottom: {foot:?}"
        );
        assert_eq!(foot.seen, foot.rect, "the footer in sight");
        // A cell that takes no height keeps its content's, at the top of the row.
        assert!(
            side.rect.top() >= head.rect.bottom() && side.rect.height() < 40.0,
            "{side:?}"
        );
        for (first, last) in [("a0", "a39"), ("b0", "b39")] {
            assert_eq!(
                place(first).rect.top(),
                side.rect.top(),
                "{first} at the row's top"
            );
            // In sight from its top to its bottom; a cell cuts its sides at a fraction of a point.
            assert_eq!(
                place(first).seen.y_range(),
                place(first).rect.y_range(),
                "{first} in sight"
            );
            assert_eq!(place(last).seen, egui::Rect::NOTHING, "{last} out of sight");
        }
        // Each feed is cut above the footer.
        for feed in [&left, &right] {
            let cut = feed
                .iter()
                .map(|name| place(name))
                .find(|place| place.seen.is_positive() && place.seen.bottom() < place.rect.bottom())
                .expect("one post is cut at the region's end");
            assert!(cut.seen.bottom() < foot.rect.top(), "{cut:?} {foot:?}");
            assert!(
                cut.seen.bottom() > foot.rect.top() - 12.0,
                "{cut:?} {foot:?}"
            );
        }
    }

    #[test]
    fn layers_draw_their_nodes_in_one_place_each_where_its_at_says_and_as_large_as_its_size() {
        let items = buttons(&[
            "map".to_owned(),
            "pin".to_owned(),
            "tag".to_owned(),
            "after".to_owned(),
        ]);
        let layout = serde_json::json!({"column": [
            {"layers": [
                {"item": "map"},
                {"item": "pin", "at": [40, 30], "size": [100, 50]},
                {"item": "tag", "at": [300, 5]}
            ]},
            {"item": "after"}
        ]});

        let drawn = places(&items, layout, serde_json::json!({"presses": 0}), false);

        let place = |name: &str| drawn[&Id::new(name).unwrap()].rect;
        assert_eq!(
            place("map").min,
            egui::Pos2::ZERO,
            "without `at`, from the place's top left"
        );
        assert_eq!(place("map").width(), 800.0, "and across its width");
        assert_eq!(place("pin").min, egui::pos2(40.0, 30.0));
        assert_eq!(place("pin").width(), 100.0);
        assert_eq!(place("tag").min, egui::pos2(300.0, 5.0));
        assert_eq!(place("tag").width(), 500.0, "to the place's right edge");
        // The place is as tall as its tallest node, the pin's size, and what follows comes below it.
        assert!(place("map").bottom() < 80.0, "{:?}", place("map"));
        assert!(place("after").top() >= 80.0, "{:?}", place("after"));
    }

    #[test]
    fn layers_whose_places_reach_past_their_room_are_narrowed_to_it_keeping_their_shape_and_register()
     {
        let items = buttons(&[
            "map".to_owned(),
            "pin".to_owned(),
            "tag".to_owned(),
            "under".to_owned(),
            "after".to_owned(),
        ]);
        // Reaching 1,600 points across, on a board of 800: each `at` and `size` at half.
        let layout = serde_json::json!({"column": [
            {"layers": [
                {"item": "map", "size": [1200, 400]},
                {"item": "pin", "at": [1000, 300], "size": [600, 200]},
                {"item": "tag", "at": [400, 40]},
                {"item": "under"}
            ]},
            {"item": "after"}
        ]});

        let drawn = places(&items, layout, serde_json::json!({"presses": 0}), false);

        let place = |name: &str| drawn[&Id::new(name).unwrap()].rect;
        assert_eq!(place("map").min, egui::Pos2::ZERO);
        assert_eq!(place("map").width(), 600.0, "its size at half");
        assert_eq!(
            place("pin").min,
            egui::pos2(500.0, 150.0),
            "its `at` at half"
        );
        assert_eq!(place("pin").width(), 300.0);
        assert_eq!(
            place("pin").right(),
            800.0,
            "the farthest reach at the board's edge"
        );
        assert_eq!(place("tag").min, egui::pos2(200.0, 20.0));
        assert_eq!(place("tag").width(), 600.0, "to the place's right edge");
        assert_eq!(
            place("under").width(),
            800.0,
            "a node with neither fills the narrowed place"
        );
        // The place is as tall as its tallest node narrowed, the pin's bottom at 250, and what follows below it.
        assert!(place("after").top() >= 250.0, "{:?}", place("after"));
        assert!(place("after").top() < 270.0, "{:?}", place("after"));

        // Layers within their room are never enlarged.
        let layout =
            serde_json::json!({"layers": [{"item": "map", "at": [100, 0], "size": [300, 100]}]});
        let drawn = places(&items, layout, serde_json::json!({"presses": 0}), false);
        let map = drawn[&Id::new("map").unwrap()].rect;
        assert_eq!((map.min, map.width()), (egui::pos2(100.0, 0.0), 300.0));
    }

    #[test]
    fn the_8_points_above_an_item_narrow_with_the_layers_it_is_in_so_that_a_place_sized_for_it_still_holds_it()
     {
        let items = buttons(&["map".to_owned(), "pin".to_owned(), "after".to_owned()]);
        // How far below the top of its item each button is drawn: the space above the item.
        let spaces = |layout: serde_json::Value| -> Vec<f32> {
            let (_, _, drawn) =
                drawn_laid_out(&items, Some(layout), serde_json::json!({"presses": 0}));
            ["map", "pin", "after"]
                .into_iter()
                .map(|name| {
                    let id = Id::new(name).unwrap();
                    drawn.places[&id].rect.top() - drawn.items[&id].rect.top()
                })
                .collect()
        };
        // Within a 16th of a point, as egui rounds where it places what it draws.
        let near = |spaces: &[f32], expected: [f32; 3]| {
            spaces
                .iter()
                .zip(expected)
                .all(|(space, expected)| (space - expected).abs() <= 1.0 / 16.0)
        };
        let layout = |reach: u32| {
            serde_json::json!({"column": [
                {"layers": [
                    {"item": "map", "size": [reach, 100]},
                    {"item": "pin", "at": [100, 10]}
                ]},
                {"item": "after"}
            ]})
        };

        // Reaching 2,000 points across, on a board of 800: at 0.4, the pin with the map, and what follows the
        // layers not at all.
        let narrowed = spaces(layout(2000));
        assert!(near(&narrowed, [3.2, 3.2, 8.0]), "{narrowed:?}");
        // Layers within their room keep the 8 points.
        let within = spaces(layout(400));
        assert!(near(&within, [8.0, 8.0, 8.0]), "{within:?}");
    }

    #[test]
    fn a_drawing_a_track_moves_is_made_ready_once_and_never_again_as_its_clock_moves() {
        let dir = TestDir::new("shown-tracked");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let content = symbios_canvas_protocol::Content::Draw(
            serde_json::from_value(serde_json::json!({"view": [0, 0, 640, 100], "shapes": [
                {"id": "playhead", "group": [{"rect": [-2, 0, 4, 100], "fill": "red"}]}
            ]}))
            .unwrap(),
        );
        let bytes = content.stored().unwrap();
        let item = held(
            &store,
            "bars",
            |hash, size| HeldContent::Draw {
                hash,
                size,
                shapes: 2,
                view: [0.0, 0.0, 640.0, 100.0],
                drawn: None,
            },
            &bytes,
        );
        let tracks: Vec<symbios_canvas_protocol::Track> =
            serde_json::from_value(serde_json::json!([
                {"clock": "song", "item": "bars", "shape": "playhead", "property": "move",
                 "keys": [[0, [0, 0]], [16, [640, 0]]]}
            ]))
            .unwrap();
        let (wake, wakes) = mpsc::channel();
        let loader = Loader::start(store, Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let values = State::new();
        let draw = |shown: &mut Shown, position: f64| {
            let clocks = std::collections::BTreeMap::from([(
                Id::new("song").unwrap(),
                crate::controls::ClockShown {
                    now: symbios_canvas_protocol::clock::ClockNow {
                        playing: true,
                        position,
                        tempo: Some(120.0),
                    },
                    looped: None,
                },
            )]);
            let mut controls = Controls::still(&values)
                .with_clocks(clocks)
                .with_tracks(&tracks);
            ctx.run_ui(egui::RawInput::default(), |ui| {
                shown.take_ready(&loader, ui.ctx());
                shown.draw(
                    ui,
                    std::slice::from_ref(&item),
                    None,
                    &loader,
                    &mut controls,
                );
            })
            .textures_delta
            .clear();
        };
        let drawings = |shown: &Shown| -> Vec<*const draw::ShownDrawing> {
            shown
                .entries
                .values()
                .filter_map(|kept| match &kept.entry {
                    Entry::Draw(drawing) => Some(Arc::as_ptr(drawing)),
                    _ => None,
                })
                .collect()
        };

        draw(&mut shown, 0.0);
        wakes
            .recv_timeout(Duration::from_secs(10))
            .expect("the loaders make it ready");
        draw(&mut shown, 0.0);
        let made = drawings(&shown);
        assert_eq!(made.len(), 1, "made ready for its tracks");
        for position in [0.5, 1.0, 7.25, 16.0, 3.0] {
            draw(&mut shown, position);
            assert_eq!(drawings(&shown), made, "the same, at beat {position}");
        }
        assert!(
            wakes.try_recv().is_err(),
            "nothing more was asked of the loaders"
        );
        assert_eq!(shown.entries.len(), 1);
    }

    #[test]
    fn a_title_keeps_room_for_the_send_mark_of_an_item_that_sends_by_its_do_its_links_or_its_scenes_nodes()
     {
        let scene = |node: serde_json::Value| {
            item(
                serde_json::json!({"id": "view", "title": "The stand", "content": {
                    "kind": "scene", "nodes": [{"group": [node], "id": "cart"}],
                    "models": {}, "bounds": [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]
                }}),
            )
        };
        let plain = scene(serde_json::json!({"box": [1, 1, 1]}));
        assert!(!keeps_mark_room(&plain));
        let mut sends = plain.clone();
        sends.actions = serde_json::from_value(serde_json::json!([{"send": "spot"}])).unwrap();
        assert!(keeps_mark_room(&sends));
        assert!(
            keeps_mark_room(&scene(
                serde_json::json!({"box": [1, 1, 1], "id": "crate", "do": [{"send": "crate"}]})
            )),
            "a node's `do` sends as the item's"
        );
    }
}
