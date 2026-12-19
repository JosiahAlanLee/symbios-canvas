//! `snapshot` (canvas #14): a board, or one item of it, rendered off screen to a PNG when it is asked for and at no
//! other time, after symbios-overlands `src/agent/daemon/look.rs`.
//!
//! A picture gets a camera of its own, rendering into an image of the picture's size through an egui context of its
//! own. It draws what the board was when the picture was asked for, as the window draws the board in front: the
//! board's heading, the line that says where it comes from, and its items as its layout places them, from the top,
//! the page of each `pages` node that its values say and each scrolling region from its top, as its context is new;
//! or one item alone, across the picture. It draws until every content it shows is ready, is read back once, and
//! goes with its image and all that was made to render it; a few more frames let the GPU's copies go too
//! ([`RELEASE_FRAMES`]), so that between pictures nothing renders or stays but the window's. Its contents are made
//! ready by loaders of its own and kept as textures of its own context, apart from the window's.
//!
//! It is drawn at the window's pixels per point, so that its text is as large as the person sees it, and in the
//! window's theme; at the window's own size when the call names none. It works while the window is covered or
//! minimized: the app still runs its frames when woken (canvas #8), and a picture keeps it woken until it is done.
//!
//! What a picture draws follows from the [`Page`] it is given, not from the live board: the values its controls show
//! as they stood, and the clocks as they stood, which its tracks follow. A picture takes no input.
//!
//! A call may ask for moments (canvas #51): the board as it would stand with its clocks at given positions and its
//! state with given values in place, each a [`Then`] of its page, made when the call's turn comes. Nothing of a moment
//! reaches the board the person sees: no value changes, no clock moves, no event and no revision, and no cue runs. One
//! moment gives one picture. Two or more give a strip ([`Strip`]): their frames drawn one after another by the same
//! camera and context, each settled and read back once, the contents made ready once for them all, and composed into
//! one picture, left to right in rows, each frame under a band that names its moment. Between two frames the context
//! forgets its animations and what its widgets kept, as a new one would have nothing of them.
//!
//! A call may ask for the board as the full view draws it (`full`, canvas #57), as `canvas export` does for a deck: a
//! board whose layout has a `pages` node that gives the size of its page shows that node alone ([`Shows::full_page`]),
//! drawn by the full view's own [`crate::full::page`], with the picture's pixels a point fitted so that the page fills
//! the picture as it fills the window there, on the full view's letterbox where the picture's shape is another; the
//! band that asks the person to allow sound is theirs, not the page's, and is left out. Any other board is drawn as
//! the normal view draws it.
//!
//! Pictures are taken one at a time, in the order they were asked for; one that cannot be read back within
//! [`SNAPSHOT_WITHIN`] of being asked for is refused, as its call stops waiting soon after.
//!
//! A picture takes several frames: those its context needs to have its size and its contents, [`SETTLED_FRAMES`], and
//! those its readback takes. A frame that draws the window waits for the screen, which shows a frame at its own pace;
//! one that does not draw it waits for nothing. So while a picture is under way or waits its turn, and while the GPU's
//! copies of the last go, the window draws only every [`WINDOW_EVERY`] (canvas #91): a picture is taken at the pace its
//! frames are drawn, not the screen's, while the window still takes the person's input in every frame and shows it at
//! that pace.
//!
//! A canvas without a renderer (`CANVAS_HEADLESS=1`, for tests) draws nothing, and refuses every snapshot ([`ask`]).
//! One rendering without a window (`CANVAS_HEADLESS=render`, for tests that look at pixels) takes them as the canvas
//! with a window does, at [`FALLBACK_SIZE`] when the call names no size, or at the size `CANVAS_RENDER_SIZE` gives
//! ([`WindowlessSize`]), at 1 pixel per point and in the dark theme: what a window of that size and scale would show,
//! pixel for pixel.
//!
//! An answer says when its picture's pixels came back from the GPU, before its PNG is written (`drawn_at`, canvas
//! #47), so that a test can tell how long a change took from its call to the frame that shows it.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bevy::asset::RenderAssetUsages;
use bevy::camera::{ImageRenderTarget, RenderTarget};
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::render::gpu_readback::{ReadbackComplete, ReadbackOnce};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::render::renderer::RenderDevice;
use bevy::render::view::Msaa;
use bevy::window::PrimaryWindow;
use bevy_egui::{EguiContext, EguiManagedTextures, EguiSchedule, PrimaryEguiContext, egui};
use image::{ExtendedColorType, ImageEncoder};
use symbios_canvas_protocol::{
    Answer, Bytes, Call, Clocks, Code, Failure, HeldContent, HeldItem, Id, Looked,
    MAX_CONTENT_BYTES, Moment, Node, Request, Seen, Size, SnapshotFrame, SnapshotTaken, State,
    Track, check_moments, check_moments_on,
};

use crate::boards::{Boards, no_such_board};
use crate::control::Waker;
use crate::controls::{ClockShown, Controls};
use crate::feeds::Feeds;
use crate::notes::Note;
use crate::shown::{Loader, Shown};
use crate::store::Store;
use crate::{tabs, ui};

/// How long after it was asked for a picture must be read back. The socket's thread waits for an answer for
/// `Request::answer_within`, 30 s; this leaves 10 s to write the PNG and send it, and a picture of the largest size
/// takes a few of them to write in a debug build.
pub const SNAPSHOT_WITHIN: Duration = Duration::from_secs(20);

/// How many frames in a row a picture is drawn at its size, with every content it shows ready, before it is read
/// back: a new context lays out its fonts in its first pass, and a layout can take another to settle.
const SETTLED_FRAMES: u32 = 3;

/// How many frames the app runs after a picture went, so that the GPU's copies of what rendered it go too: Bevy lets
/// a render texture go once it has gone unused for 3 frames, a readback buffer after 10, and a removed image at the
/// next frame's extraction. Without them an idle canvas would hold them until something woke it, up to hundreds of
/// MiB after a picture of the largest size.
const RELEASE_FRAMES: u32 = 12;

/// How often at most the window draws while pictures are taken (canvas #91): 20 times a second, often enough that a
/// person sees the window follow them, and seldom enough that the screen has taken the frame before by then, so that
/// it seldom holds a frame up. A frame that draws the window waits until the screen has taken the frame before: on a
/// window canvas, measured for canvas #91, the nine frames of a picture went at 30 a second when each drew the window,
/// 270 ms a picture, and at a few milliseconds a frame when they did not.
const WINDOW_EVERY: Duration = Duration::from_millis(50);

/// The size of a picture taken while the window reports none, as a minimized window may, or by a canvas that renders
/// without a window.
const FALLBACK_SIZE: Size = Size {
    width: 1280,
    height: 800,
};

/// The size a canvas that renders without a window takes for its window's (canvas #47): what `CANVAS_RENDER_SIZE`
/// gives, such as `320x200`, so that a test can have small pictures from a call that names no size, as
/// `board apply --snapshot` names none; [`FALLBACK_SIZE`] when it is not set. A canvas with a window reads no such
/// variable, as its window has a size.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowlessSize(Size);

impl WindowlessSize {
    /// The size `CANVAS_RENDER_SIZE` gives, or [`FALLBACK_SIZE`] without it; why not, for a value that is no size
    /// within [`Size::MIN`] and [`Size::MAX`].
    pub fn of_env(env: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let Some(value) = env("CANVAS_RENDER_SIZE") else {
            return Ok(Self(FALLBACK_SIZE));
        };
        let size = value
            .to_str()
            .ok_or_else(|| Failure::new(Code::BadArguments, "it is not UTF-8", ""))
            .and_then(str::parse::<Size>)
            .and_then(|size| size.check().map(|()| size))
            .map_err(|failure| format!("CANVAS_RENDER_SIZE: {}", failure.message))?;
        Ok(Self(size))
    }
}

/// The height of a strip's band, which names a frame's moment above it, in points: one line of [`BAND_TEXT_POINTS`].
const BAND_POINTS: f32 = 22.0;

/// The size of a band's words, in points.
const BAND_TEXT_POINTS: f32 = 14.0;

/// How far a band's words start from the frame's left edge, in points.
const BAND_MARGIN_POINTS: f32 = 6.0;

/// The hint of a failure that only a bug in the canvas could cause.
const BUG: &str = "this is a bug in the canvas: report it with the command";

/// The schedule a picture's egui context draws in.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct SnapshotPass;

/// Marks the camera a picture is taken with.
#[derive(Component)]
struct SnapshotCamera;

/// Adds snapshots to a canvas that renders: the one with a window, and one rendering without a window for tests. A
/// canvas without a renderer has nothing to take them with: it never adds this, and [`ask`] refuses them.
pub fn plugin(app: &mut App) {
    app.init_resource::<Snapshots>()
        .add_systems(SnapshotPass, draw)
        .add_systems(Last, (advance, pace_the_window).chain());
}

/// What a picture shows, as it was when the picture was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The session the board belongs to.
    pub session: Id,
    /// The board.
    pub board: Id,
    /// The board's revision.
    pub revision: u64,
    /// The values of the board's state, which its controls show as they stood.
    pub values: State,
    /// The board's clocks as they stood, which its transports and its expressions show (canvas #49).
    pub clocks: BTreeMap<Id, ClockShown>,
    /// The board's tracks, drawn at the positions of its clocks as they stood (canvas #50). Its transitions are
    /// drawn as they end: a snapshot's page keeps none.
    pub tracks: Vec<Track>,
    /// The board's notes, which its items show as pins and badges, as the window does ([`crate::notes`]).
    pub notes: Vec<Note>,
    /// The entries of the board's feeds, which its feeds show as the window does, with the field empty
    /// ([`crate::feeds`]).
    pub feeds: Feeds,
    /// The board's sound items that played as the picture was asked for, which their buttons show as playing, by their
    /// ids (canvas #30).
    pub sounding: Vec<Id>,
    /// Whether the board asked for sound to be allowed as the picture was asked for: its page shows the line under its
    /// title, with the button "Allow sound here" (canvas #30).
    pub asks_sound: bool,
    /// The whole board, or one item of it.
    pub shows: Shows,
    /// The moments the call asked for, in their order, each the values and the clocks its frame is drawn with in
    /// place of `values` and `clocks` (canvas #51); none for a picture of the board as it stood.
    pub moments: Vec<Then>,
}

impl Page {
    /// The values and the clocks the frame of the moment `index` is drawn with: the moment's, or with no moments the
    /// page's own.
    fn at(&self, index: usize) -> (&State, &BTreeMap<Id, ClockShown>) {
        match self.moments.get(index) {
            Some(then) => (&then.values, &then.clocks),
            None => (&self.values, &self.clocks),
        }
    }
}

/// A board at one moment of a snapshot (canvas #51): its values with the moment's in place, its clocks with the
/// moment's at their positions, and the words of the band that names it in a strip.
#[derive(Debug, Clone, PartialEq)]
pub struct Then {
    /// The words of its band ([`Moment::words`]).
    pub words: String,
    /// The board's values with the moment's in place.
    pub values: State,
    /// The board's clocks with the moment's at their positions.
    pub clocks: BTreeMap<Id, ClockShown>,
}

impl Then {
    /// The board whose values are `values` and whose clocks stand as `clocks` show them, as its document declares them
    /// in `declared`, at `moment`, checked against it already ([`check_moments_on`]): each value the moment gives in
    /// place, and each clock it names at its position as a seek takes one, wrapped by its loop, one below 0 a
    /// count-in. A clock the moment leaves out stands where it stands, and whether each plays is as it is. With values
    /// of its own, each clock's tempo is the one its document gives with them, as a clock follows its tempo.
    pub fn of(
        values: &State,
        clocks: &BTreeMap<Id, ClockShown>,
        declared: &Clocks,
        moment: &Moment,
    ) -> Self {
        let mut values = values.clone();
        values.extend(
            moment
                .state
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        let mut clocks = clocks.clone();
        for (name, shown) in &mut clocks {
            if let Some(beats) = moment.clocks.get(name) {
                shown.now.position = crate::clocks::place(*beats, 0.0, shown.looped);
            }
            if !moment.state.is_empty()
                && let Some(clock) = declared.get(name)
            {
                shown.now.tempo = clock.tempo_with(&|name| values.get(name));
            }
        }
        Self {
            words: moment.words(),
            values,
            clocks,
        }
    }
}

/// How a snapshot's frames lie in its picture (canvas #51): one frame of the snapshot's size for a picture of now or
/// of one moment; for two moments or more, a frame for each, in their order, left to right in rows, as many a row as
/// fit in the widest picture a snapshot makes, [`Size::MAX`], each under a band that names its moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Strip {
    /// The size of each frame's picture of the board, the snapshot's.
    frame: Size,
    /// The height of the band above each frame, in pixels; 0 for a picture of one frame.
    band: u32,
    /// How many frames.
    count: u32,
    /// How many frames a row.
    across: u32,
}

impl Strip {
    /// The strip of `count` frames of `frame`, each under a band `band` pixels high when there are two or more; too
    /// large when it would pass [`Size::MAX`] pixels a side, before anything is drawn.
    fn of(frame: Size, band: u32, count: usize) -> Result<Self, Failure> {
        let count = u32::try_from(count.max(1)).unwrap_or(u32::MAX);
        let band = if count > 1 { band } else { 0 };
        let across = (Size::MAX / frame.width.max(1)).clamp(1, count);
        let strip = Self {
            frame,
            band,
            count,
            across,
        };
        let size = strip.size();
        if size.width > Size::MAX || size.height > Size::MAX {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "a strip of {count} moments of {frame}, {across} a row under a band of {band} pixels, would be \
                     {size}, past the {} pixels a side of the largest picture",
                    Size::MAX
                ),
                "ask for fewer moments at once, or for a smaller size",
            ));
        }
        Ok(strip)
    }

    /// The size a frame is drawn at: its picture with its band above it.
    fn target(&self) -> Size {
        Size {
            width: self.frame.width,
            height: self.frame.height.saturating_add(self.band),
        }
    }

    /// How many rows of frames.
    fn rows(&self) -> u32 {
        self.count.div_ceil(self.across)
    }

    /// The size of the whole picture.
    fn size(&self) -> Size {
        let target = self.target();
        Size {
            width: target.width.saturating_mul(self.across),
            height: target.height.saturating_mul(self.rows()),
        }
    }

    /// Where the frame `index` is drawn in the picture, its band's top left, in pixels.
    fn corner(&self, index: u32) -> (u32, u32) {
        let target = self.target();
        (
            (index % self.across) * target.width,
            (index / self.across) * target.height,
        )
    }

    /// Where each frame is in the picture, as the answer says it, each with the words of its band; none for a picture
    /// of one frame.
    fn frames(&self, page: &Page) -> Vec<SnapshotFrame> {
        if self.count < 2 {
            return Vec::new();
        }
        page.moments
            .iter()
            .zip(0..)
            .map(|(then, index)| {
                let (x, y) = self.corner(index);
                SnapshotFrame {
                    x,
                    y: y + self.band,
                    width: self.frame.width,
                    height: self.frame.height,
                    band: self.band,
                    words: then.words.clone(),
                }
            })
            .collect()
    }
}

/// The height of a band in pixels at `pixels_per_point`.
fn band_pixels(pixels_per_point: f32) -> u32 {
    // At most 22 points at 8 pixels a point, far within a u32.
    (BAND_POINTS * pixels_per_point).ceil().clamp(1.0, 1024.0) as u32
}

/// The whole board, or one item of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Shows {
    /// The board, as the window shows it in front.
    Board {
        /// Its title.
        title: String,
        /// Its layout; `None` for the default, one column.
        layout: Option<Node>,
        /// Its items, in the order they were put.
        items: Vec<HeldItem>,
        /// Whether it is drawn as the full view draws it (canvas #57): the page of its `pages` node that gives the
        /// size of its page alone, fitted to the picture ([`Shows::full_page`]).
        full: bool,
    },
    /// One item alone, across the picture's width.
    Item(HeldItem),
}

impl Shows {
    /// The `pages` node a picture drawn as the full view draws it shows alone, with the size of its page in points:
    /// the one of the board's layout that gives the size of its page ([`Node::sized_pages`]), for a picture of the
    /// whole board asked for with `full`; none for any other picture, which is drawn as the normal view draws it.
    fn full_page(&self) -> Option<(&Node, [f64; 2])> {
        match self {
            Self::Board {
                layout: Some(layout),
                full: true,
                ..
            } => layout
                .sized_pages()
                .and_then(|node| node.size.map(|size| (node, size))),
            _ => None,
        }
    }
}

/// How the window looks, which a picture follows: its size in pixels, its pixels per point, and its theme.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    size: Size,
    pixels_per_point: f32,
    theme: egui::Theme,
}

impl Look {
    /// The window's look as it is now. A window that reports no size, as a minimized one may, is taken as
    /// [`FALLBACK_SIZE`]; one of a side past [`Size::MAX`] as that side's most. A canvas without a window, which
    /// renders for tests, has no primary egui context either: its look is its [`WindowlessSize`], [`FALLBACK_SIZE`]
    /// unless a test set one, at 1 pixel per point, in the dark theme.
    fn of_window(world: &mut World) -> Self {
        let windowless = world
            .get_resource::<WindowlessSize>()
            .map_or(FALLBACK_SIZE, |windowless| windowless.0);
        let size = world
            .query_filtered::<&Window, With<PrimaryWindow>>()
            .iter(world)
            .next()
            .map_or(windowless, |window| {
                fitted(window.physical_width(), window.physical_height())
            });
        let (pixels_per_point, theme) = world
            .query_filtered::<&mut EguiContext, With<PrimaryEguiContext>>()
            .iter_mut(world)
            .next()
            .map_or((1.0, egui::Theme::Dark), |mut context| {
                let ctx = context.get_mut();
                // The person's, while the full view fits the window's zoom to a page (canvas #52).
                (crate::full::person_pixels_per_point(ctx), ctx.theme())
            });
        Self {
            size,
            pixels_per_point: if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
                pixels_per_point
            } else {
                1.0
            },
            theme,
        }
    }
}

/// A window's size as a picture takes it: [`FALLBACK_SIZE`] when a side is under [`Size::MIN`], and each side at
/// most [`Size::MAX`].
fn fitted(width: u32, height: u32) -> Size {
    if width < Size::MIN || height < Size::MIN {
        return FALLBACK_SIZE;
    }
    Size {
        width: width.min(Size::MAX),
        height: height.min(Size::MAX),
    }
}

/// A picture asked for: what it shows, in which look, how its frames lie in it and at which size, where its answer
/// goes, and when it was asked for.
struct Asked {
    page: Page,
    look: Look,
    /// How its frames lie in its picture.
    strip: Strip,
    /// Whether the call asked for moments, so that the answer says how many.
    with_moments: bool,
    /// Whether the call asked what the picture shows of each item (canvas #82).
    with_items: bool,
    reply: mpsc::Sender<Answer>,
    at: Instant,
}

/// A picture being taken: its camera, the image the camera renders into, the contents it shows as its own context
/// has them and its own loaders make them ready, and how far it has come.
struct Taking {
    asked: Asked,
    camera: Entity,
    target: Handle<Image>,
    shown: Shown,
    loader: Loader,
    stage: Stage,
    /// The frame being drawn, the moment's place among the page's moments; 0 for a picture of one.
    frame: usize,
    /// The pixels of the frames drawn before it, as they came back from the GPU.
    drawn: Vec<Vec<u8>>,
    /// Whether the frame was just begun, after another, so that the context forgets what the frame before left in it.
    fresh: bool,
    /// The colour the frames' bands are drawn in, which fills what of the picture no frame takes.
    ground: [u8; 3],
    /// What the last pass drew of each item, for a call that asked for it ([`looked_at`]).
    looked: Option<Vec<Looked>>,
}

/// How far a picture has come.
enum Stage {
    /// Drawn, so far this many frames in a row at its size with every content it shows ready.
    Drawing { settled: u32 },
    /// Read back: the readback, and its bytes once they land.
    Reading {
        readback: Entity,
        data: Option<Landed>,
    },
}

/// A picture's pixels as they came back from the GPU, and when they came (canvas #47).
struct Landed {
    data: Vec<u8>,
    /// When they came, in microseconds since the Unix epoch: the answer's `drawn_at`.
    drawn_at: u64,
}

/// The pictures asked for: the one being taken, and those waiting their turn, oldest first.
#[derive(Resource, Default)]
pub struct Snapshots {
    taking: Option<Taking>,
    waiting: VecDeque<Asked>,
    /// Frames still to run after the last picture went ([`RELEASE_FRAMES`]).
    release: u32,
}

/// Takes a `snapshot` call. One that cannot be taken is refused on `reply` at once; any other waits its turn, and
/// `reply` gets its picture, or why there is none, once it has been taken.
pub fn ask(world: &mut World, call: &Call, reply: mpsc::Sender<Answer>) {
    match asked(world, call) {
        Ok(Wanted {
            page,
            look,
            strip,
            with_moments,
            with_items,
        }) => {
            world.resource_mut::<Snapshots>().waiting.push_back(Asked {
                page,
                look,
                strip,
                with_moments,
                with_items,
                reply,
                at: Instant::now(),
            });
        }
        Err(failure) => refuse(reply, failure),
    }
}

/// What a `snapshot` call asks for, before it is answered.
struct Wanted {
    page: Page,
    look: Look,
    strip: Strip,
    with_moments: bool,
    with_items: bool,
}

/// What a `snapshot` call asks for: its page, its size, the window's look and how its frames lie in its picture; or
/// why it cannot be taken. The session is checked first, as for every request; then the size, the moments' own shape
/// ([`check_moments`]), that a call with `look` asks for one frame (canvas #82), the board and the item, the moments
/// against the board ([`check_moments_on`]), and last whether a strip of them fits the largest picture
/// ([`Strip::of`]): all before anything is drawn.
fn asked(world: &mut World, call: &Call) -> Result<Wanted, Failure> {
    let Request::Snapshot {
        board,
        item,
        size,
        moments,
        full,
        look: with_items,
    } = &call.request
    else {
        return Err(Failure::new(
            Code::Internal,
            format!("`{}` was taken for a snapshot", call.request.command()),
            BUG,
        ));
    };
    let session = call.require_session()?;
    if !world.contains_resource::<Snapshots>() {
        return Err(Failure::new(
            Code::Internal,
            "this canvas runs without a window or a renderer (`CANVAS_HEADLESS=1`, which is for tests) and draws \
             nothing, so it takes no snapshot",
            "take snapshots from a canvas with its window: run `canvas restart` without `CANVAS_HEADLESS` set; a \
             test that looks at pixels starts the canvas with `CANVAS_HEADLESS=render`",
        ));
    }
    if let Some(size) = size {
        size.check()?;
    }
    let moments = moments.as_deref();
    if let Some(moments) = moments {
        check_moments(moments)?;
    }
    if *with_items && moments.is_some_and(|moments| moments.len() > 1) {
        return Err(Failure::new(
            Code::BadRequest,
            format!(
                "`look` says where one picture shows each item, and this call asks for {} moments, each a frame \
                 of its own",
                moments.map_or(0, <[Moment]>::len)
            ),
            "ask for the look of one moment a call, or leave `look` out",
        ));
    }
    let found = world
        .resource::<Boards>()
        .find(session, board)
        .ok_or_else(|| no_such_board(board))?;
    let shows = match item {
        Some(item) => Shows::Item(
            found
                .items
                .iter()
                .find(|held| held.id == *item)
                .cloned()
                .ok_or_else(|| no_such_item(board, item))?,
        ),
        None => Shows::Board {
            title: found.title.clone(),
            layout: found.layout.clone(),
            items: found.items.clone(),
            full: *full,
        },
    };
    if let Some(moments) = moments {
        check_moments_on(moments, board, &found.clocks, &found.state, &found.values)?;
    }
    let clocks = found.clocks_shown(world.resource::<Boards>().clock_time());
    let page = Page {
        session: session.clone(),
        board: board.clone(),
        revision: found.revision,
        moments: moments
            .unwrap_or_default()
            .iter()
            .map(|moment| Then::of(&found.values, &clocks, &found.clocks, moment))
            .collect(),
        values: found.values.clone(),
        clocks,
        tracks: found.tracks.clone(),
        notes: found.notes.list.clone(),
        feeds: found.feeds.clone(),
        sounding: world
            .resource::<Boards>()
            .sounds
            .sounding_on(session, board),
        asks_sound: world.resource::<Boards>().sounds.asks(session, board),
        shows,
    };
    let mut look = Look::of_window(world);
    let size = size.unwrap_or(look.size);
    // Drawn as the full view draws it, the page fills the picture as it fills the window there (canvas #57): at a zoom
    // of 1 a picture's points are its pixels.
    if let Some((_, page_size)) = page.shows.full_page() {
        look.pixels_per_point = crate::full::fitting_zoom(
            1.0,
            egui::vec2(size.width as f32, size.height as f32),
            (0.0, 0.0),
            page_size,
        );
    }
    let strip = Strip::of(size, band_pixels(look.pixels_per_point), page.moments.len())?;
    Ok(Wanted {
        page,
        look,
        strip,
        with_moments: moments.is_some(),
        with_items: *with_items,
    })
}

/// The failure for an item the board does not have.
fn no_such_item(board: &Id, item: &Id) -> Failure {
    Failure::new(
        Code::NoSuchItem,
        format!("board `{board}` has no item `{item}`"),
        format!("`canvas board get {board}` lists the board's items"),
    )
}

/// Sends `failure` as the answer on `reply`.
fn refuse(reply: mpsc::Sender<Answer>, failure: Failure) {
    // INTENTIONAL: the client may have stopped waiting; there is nobody left to tell.
    let _ = reply.send(failure.into());
}

/// The failure for a picture that could not be ready in time.
fn too_late() -> Failure {
    Failure::new(
        Code::Internal,
        format!(
            "the snapshot was not ready within {} s of being asked for",
            SNAPSHOT_WITHIN.as_secs()
        ),
        "ask again; if it happens again, the canvas's log says what the app was doing",
    )
}

/// What a picture under way does next.
enum Next {
    Wait,
    Read(Handle<Image>),
    Finish(Landed),
}

/// Every frame: takes the picture under way a step further, or starts the next one, and keeps the loop woken while
/// any is under way or waiting, and for [`RELEASE_FRAMES`] after the last went. A picture that cannot be read back in
/// time is refused, and goes.
fn advance(world: &mut World) {
    let late = world
        .resource::<Snapshots>()
        .taking
        .as_ref()
        .is_some_and(|taking| taking.asked.at.elapsed() > SNAPSHOT_WITHIN);
    if late && let Some(taking) = world.resource_mut::<Snapshots>().taking.take() {
        clear_away(world, &taking);
        refuse(taking.asked.reply, too_late());
    }
    let next = world
        .resource_mut::<Snapshots>()
        .taking
        .as_mut()
        .map(|taking| match &mut taking.stage {
            Stage::Drawing { settled } if *settled >= SETTLED_FRAMES => {
                Next::Read(taking.target.clone())
            }
            Stage::Drawing { .. } => Next::Wait,
            Stage::Reading { data, .. } => data.take().map_or(Next::Wait, Next::Finish),
        });
    match next {
        None => start_next(world),
        Some(Next::Wait) => {}
        Some(Next::Read(target)) => {
            // Once: by now the image has been rendered into for frames, so the GPU has it to copy.
            let readback = world
                .spawn(ReadbackOnce::texture(target))
                .observe(on_picture)
                .id();
            if let Some(taking) = world.resource_mut::<Snapshots>().taking.as_mut() {
                taking.stage = Stage::Reading {
                    readback,
                    data: None,
                };
            }
        }
        Some(Next::Finish(landed)) => {
            if let Some(landed) = next_frame(world, landed)
                && let Some(taking) = world.resource_mut::<Snapshots>().taking.take()
            {
                clear_away(world, &taking);
                let Taking {
                    asked,
                    mut drawn,
                    ground,
                    looked,
                    ..
                } = taking;
                let drawn_at = landed.drawn_at;
                drawn.push(landed.data);
                finish(asked, (drawn, looked), drawn_at, ground);
            }
        }
    }
    let wake = {
        let mut snapshots = world.resource_mut::<Snapshots>();
        let busy = snapshots.taking.is_some() || !snapshots.waiting.is_empty();
        let releasing = !busy && snapshots.release > 0;
        if releasing {
            snapshots.release -= 1;
        }
        busy || releasing
    };
    if wake {
        world.resource::<Waker>().wake();
    }
}

/// Every frame, after [`advance`]: has the window's camera draw in the frame or not, as [`window_draws`] says, as of
/// the frame's real time ([`Time<Real>`]): in the window, the instant the renderer sent as it finished an earlier
/// frame, and otherwise the frame's start. A canvas that renders without a window has no such camera.
fn pace_the_window(
    snapshots: Res<Snapshots>,
    time: Res<Time<Real>>,
    mut window: Query<&mut Camera, With<PrimaryEguiContext>>,
    mut drawn: Local<Option<Instant>>,
) {
    let busy = snapshots.taking.is_some() || !snapshots.waiting.is_empty() || snapshots.release > 0;
    let now = time.last_update().unwrap_or_else(Instant::now);
    let draws = window_draws(busy, *drawn, now);
    if draws {
        *drawn = Some(now);
    }
    for mut camera in &mut window {
        if camera.is_active != draws {
            camera.is_active = draws;
        }
    }
}

/// Whether the window draws in the frame of `now`, its last frame having been drawn at `drawn` (canvas #91): in every
/// frame while the canvas is not `busy` with pictures, one under way, one waiting its turn or the copies of the last
/// still going, and while it is, only once [`WINDOW_EVERY`] has passed since. So the frame in which the canvas is no
/// longer busy draws the window, and the window never rests on a frame it skipped.
fn window_draws(busy: bool, drawn: Option<Instant>, now: Instant) -> bool {
    !busy || drawn.is_none_or(|at| now.saturating_duration_since(at) >= WINDOW_EVERY)
}

/// Takes a frame's pixels and begins the next frame, when the picture under way has a moment more to draw: its
/// readback goes, and the next frame is drawn and read back as the first was, by the same camera into the same image.
/// The pixels are given back when it did not, as they are then the last frame's.
fn next_frame(world: &mut World, landed: Landed) -> Option<Landed> {
    let mut snapshots = world.resource_mut::<Snapshots>();
    let Some(taking) = snapshots.taking.as_mut() else {
        return Some(landed);
    };
    let more = u32::try_from(taking.frame + 1).is_ok_and(|next| next < taking.asked.strip.count);
    let Stage::Reading { readback, .. } = taking.stage else {
        return Some(landed);
    };
    if !more {
        return Some(landed);
    }
    taking.drawn.push(landed.data);
    taking.frame += 1;
    taking.fresh = true;
    taking.stage = Stage::Drawing { settled: 0 };
    world.despawn(readback);
    None
}

/// Starts the next picture waiting, passing over and refusing those that waited too long already.
fn start_next(world: &mut World) {
    while let Some(asked) = world.resource_mut::<Snapshots>().waiting.pop_front() {
        if asked.at.elapsed() > SNAPSHOT_WITHIN {
            refuse(asked.reply, too_late());
            continue;
        }
        if let Some(taking) = start(world, asked) {
            world.resource_mut::<Snapshots>().taking = Some(taking);
            return;
        }
    }
}

/// A picture's camera, rendering into an image of its size at the window's pixels per point, with loaders of its own;
/// `None`, and the call refused, when no loader could start.
fn start(world: &mut World, asked: Asked) -> Option<Taking> {
    let loader = match Loader::start(
        world.resource::<Store>().clone(),
        world.resource::<Waker>().clone(),
    ) {
        // Its scenes on stages of their own, built as the window's are, and gone with the picture's loader.
        Ok(loader) => match world.get_resource_mut::<crate::views::Views>() {
            Some(mut views) => loader.with_views(views.link(false)),
            None => loader,
        },
        Err(message) => {
            refuse(asked.reply, Failure::new(Code::Internal, message, BUG));
            return None;
        }
    };
    let target = world
        .resource_mut::<Assets<Image>>()
        .add(target_image(asked.strip.target()));
    let camera = world
        .spawn((
            Camera2d,
            RenderTarget::Image(ImageRenderTarget {
                handle: target.clone(),
                scale_factor: asked.look.pixels_per_point,
            }),
            // egui draws without multisampling; samples would only cost memory.
            Msaa::Off,
            EguiSchedule::new(SnapshotPass),
            SnapshotCamera,
        ))
        .id();
    Some(Taking {
        asked,
        camera,
        target,
        shown: Shown::default(),
        loader,
        stage: Stage::Drawing { settled: 0 },
        frame: 0,
        drawn: Vec::new(),
        fresh: false,
        ground: [0; 3],
        looked: None,
    })
}

/// The image a picture's camera renders into, which the GPU can copy out: the colours as the window's are, in sRGB.
/// It starts without contents, as the camera clears it before it is drawn on.
fn target_image(size: Size) -> Image {
    let mut image = Image::new_uninit(
        Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage =
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::TEXTURE_BINDING;
    image
}

/// Draws the picture under way in its own context, from its page, and counts the frames in a row it was drawn at its
/// size with every content it shows ready. The first passes of a new context come before it has the picture's size,
/// and the picture's first scale: drawn in them, a board would ask for contents the picture never shows, and the
/// picture would wait for them. Nothing is drawn until the size is right.
///
/// A frame of a strip draws its moment's values and clocks, under a band that names the moment; the first pass of
/// a frame after another has the context forget its animations, what its widgets kept and where its areas were, so
/// that the frame is drawn as a new context would draw it.
fn draw(
    mut context: Single<&mut EguiContext, With<SnapshotCamera>>,
    mut snapshots: ResMut<Snapshots>,
) {
    let Some(taking) = snapshots.taking.as_mut() else {
        return;
    };
    let ctx = context.get_mut();
    if std::mem::take(&mut taking.fresh) {
        ctx.clear_animations();
        ctx.memory_mut(|memory| {
            memory.data.clear();
            memory.reset_areas();
        });
    }
    ctx.set_theme(taking.asked.look.theme);
    taking.shown.take_ready(&taking.loader, ctx);
    let viewport = ctx.viewport_rect();
    let size = taking.asked.strip.target();
    let pixels_per_point = taking.asked.look.pixels_per_point;
    let points = egui::vec2(size.width as f32, size.height as f32) / pixels_per_point;
    if (viewport.size() - points).abs().max_elem() >= 1.0 {
        if let Stage::Drawing { settled } = &mut taking.stage {
            *settled = 0;
        }
        return;
    }
    let page = &taking.asked.page;
    let mut room = viewport;
    if taking.asked.strip.band > 0 {
        room.min.y += taking.asked.strip.band as f32 / pixels_per_point;
        let band = egui::Rect::from_min_max(viewport.min, egui::pos2(viewport.max.x, room.min.y));
        let visuals = ctx.global_style().visuals.clone();
        let words = page
            .moments
            .get(taking.frame)
            .map_or("", |then| then.words.as_str());
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(band);
        painter.rect_filled(band, 0.0, visuals.extreme_bg_color);
        painter.text(
            band.left_center() + egui::vec2(BAND_MARGIN_POINTS, 0.0),
            egui::Align2::LEFT_CENTER,
            words,
            egui::FontId::proportional(BAND_TEXT_POINTS),
            visuals.text_color(),
        );
        let [red, green, blue, _] = visuals.extreme_bg_color.to_array();
        taking.ground = [red, green, blue];
    }
    let mut root = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("snapshot"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(room),
    );
    let (values, clocks) = page.at(taking.frame);
    let full_page = page.shows.full_page();
    // The full view's page takes the whole room, as the window's does: its panel has no frame, whose margin would
    // leave the page less room than the picture.
    let panel = match full_page {
        Some(_) => egui::CentralPanel::default().frame(egui::Frame::NONE),
        None => egui::CentralPanel::default(),
    };
    let with_items = taking.asked.with_items;
    let looked = panel.show(&mut root, |ui| match &page.shows {
        Shows::Board {
            title,
            layout,
            items,
            ..
        } => {
            let shows = ui::Page {
                heading: &tabs::heading(title, &page.board),
                session: &page.session,
                board: &page.board,
                revision: page.revision,
                items,
                layout: layout.as_ref(),
                // A snapshot draws the board as it is, not how it stands with its agent now (canvas #46).
                heard: None,
                // The band that asks for sound is the person's, not the page's: a picture drawn as the full view draws
                // it leaves it out (canvas #57).
                asks_sound: page.asks_sound && full_page.is_none(),
            };
            let mut controls = Controls::still(values)
                .with_clocks(clocks.clone())
                .with_tracks(&page.tracks)
                .with_notes(&page.notes)
                .with_feeds(&page.session, &page.feeds)
                .with_sounding(page.sounding.iter().cloned());
            match full_page {
                Some(sized) => crate::full::page(
                    ui,
                    sized,
                    &shows,
                    &mut taking.shown,
                    &taking.loader,
                    &mut controls,
                ),
                None => ui::page(ui, &shows, &mut taking.shown, &taking.loader, &mut controls),
            }
            with_items
                .then(|| looked_at(items, &taking.shown, controls, viewport, pixels_per_point))
        }
        // An item alone takes the room the picture leaves it below its band, not the screen's height, which holds the
        // band too: a feed so fits its picture, and a frame of a strip draws it as a picture of its size does.
        Shows::Item(item) => {
            let room = ui.available_height();
            taking.shown.on_board(&page.session, &page.board);
            let mut controls = Controls::still(values)
                .with_clocks(clocks.clone())
                .with_tracks(&page.tracks)
                .with_notes(&page.notes)
                .with_feeds(&page.session, &page.feeds)
                .with_sounding(page.sounding.iter().cloned());
            taking
                .shown
                .draw_alone(ui, item, Some(room), &taking.loader, &mut controls);
            with_items.then(|| {
                looked_at(
                    std::slice::from_ref(item),
                    &taking.shown,
                    controls,
                    viewport,
                    pixels_per_point,
                )
            })
        }
    });
    // As the pass that is read back drew it: each pass says it anew, and the last one is the picture's.
    taking.looked = looked.inner;
    // Its scenes' stages too, rendered since their models came (canvas #22).
    let ready =
        !taking.shown.waiting() && taking.loader.views().is_none_or(crate::views::all_ready);
    if let Stage::Drawing { settled } = &mut taking.stage {
        *settled = if ready { *settled + 1 } else { 0 };
    }
}

/// What a pass shows of each of `items`, in their order (canvas #82): where it drew it, in the picture's pixels, a
/// point of the pass being `pixels_per_point` of them and the picture's top left corner the `picture`'s; how much of
/// that place is inside the picture and inside the region that scrolls it, if one does; what the item leaves out of
/// its content, as `shown` has it ready ([`Shown::cut_of`]); and for an image, the size its picture is drawn at beside
/// the size of its file. `controls` are the pass's, which noted each place as it drew.
fn looked_at(
    items: &[HeldItem],
    shown: &Shown,
    controls: Controls<'_>,
    picture: egui::Rect,
    pixels_per_point: f32,
) -> Vec<Looked> {
    let cuts: Vec<_> = items
        .iter()
        .map(|item| shown.cut_of(item, &controls))
        .collect();
    let drawn = controls.finish();
    let pixels = |points: f32| (points * pixels_per_point).round();
    items
        .iter()
        .zip(cuts)
        .map(|(item, cut)| {
            let place = drawn.items.get(&item.id);
            let seen = match place {
                Some(place) => {
                    let seen = place.seen.intersect(picture);
                    if !seen.is_positive() {
                        Seen::None
                    } else if (seen.width() - place.rect.width()).abs() < 0.5
                        && (seen.height() - place.rect.height()).abs() < 0.5
                    {
                        Seen::All
                    } else {
                        Seen::Part
                    }
                }
                None => Seen::None,
            };
            let image = match (&item.content, drawn.images.get(&item.id)) {
                (HeldContent::Image { width, height, .. }, Some((place, true))) => Some((
                    [
                        pixels(place.rect.width()) as u32,
                        pixels(place.rect.height()) as u32,
                    ],
                    [*width, *height],
                )),
                _ => None,
            };
            Looked {
                id: item.id.clone(),
                at: place.map(|place| {
                    [
                        pixels(place.rect.left() - picture.left()) as i32,
                        pixels(place.rect.top() - picture.top()) as i32,
                        pixels(place.rect.width()) as i32,
                        pixels(place.rect.height()) as i32,
                    ]
                }),
                seen,
                cut,
                drawn: image.map(|(drawn, _)| drawn),
                pixels: image.map(|(_, pixels)| pixels),
            }
        })
        .collect()
}

/// The readback landed: its bytes are the picture, taken over rather than copied, as they can be 64 MiB. This is the
/// moment its pixels came back from the GPU, the frame that shows the board drawn, which the answer's `drawn_at`
/// says (canvas #47): the first the app hears of them, before anything is done with them.
fn on_picture(mut landed: On<ReadbackComplete>, mut snapshots: ResMut<Snapshots>) {
    let drawn_at = unix_micros(SystemTime::now());
    let landed = landed.event_mut();
    if let Some(Taking {
        stage: Stage::Reading { readback, data },
        ..
    }) = snapshots.taking.as_mut()
        && *readback == landed.entity
        && data.is_none()
    {
        *data = Some(Landed {
            data: std::mem::take(&mut landed.data),
            drawn_at,
        });
    }
}

/// `time` in microseconds since the Unix epoch; 0 for a time before it, which a system clock set right never gives.
fn unix_micros(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
    })
}

/// The picture's camera, its image and its readback go, and the textures of its context ([`free_textures`]): nothing
/// renders for the picture any more, and the next [`RELEASE_FRAMES`] frames let the GPU's copies go.
fn clear_away(world: &mut World, taking: &Taking) {
    world.despawn(taking.camera);
    if let Stage::Reading { readback, .. } = taking.stage {
        world.despawn(readback);
    }
    free_textures(world, taking.camera);
    world.resource_mut::<Assets<Image>>().remove(&taking.target);
    world.resource_mut::<Snapshots>().release = RELEASE_FRAMES;
}

/// Frees the textures bevy_egui made for the egui context of `camera`: its fonts and the images it showed. bevy_egui
/// keeps them by the camera, and frees one only when a pass of its context lets go of it; a context whose camera is
/// gone has no more passes, so without this each picture would leave its textures behind.
fn free_textures(world: &mut World, camera: Entity) {
    let mut freed = Vec::new();
    if let Some(mut textures) = world.get_resource_mut::<EguiManagedTextures>() {
        textures.retain(|(context, _), texture| {
            let theirs = *context == camera;
            if theirs {
                freed.push(texture.handle.clone());
            }
            !theirs
        });
    }
    let mut images = world.resource_mut::<Assets<Image>>();
    for handle in &freed {
        images.remove(handle);
    }
}

/// The picture is read back, each of its frames, `drawn` in their order, the last at `drawn_at`: it is put together,
/// written as a PNG and answered off the frame, as a large one takes a while. What of a strip no frame takes is filled
/// with `ground`. `looked` is what the picture shows of each item, for a call that asked for it.
fn finish(
    asked: Asked,
    (drawn, looked): (Vec<Vec<u8>>, Option<Vec<Looked>>),
    drawn_at: u64,
    ground: [u8; 3],
) {
    let Asked {
        page,
        strip,
        with_moments,
        reply,
        at,
        ..
    } = asked;
    let spawned = thread::Builder::new()
        .name("canvas-snapshot".into())
        .spawn(move || {
            let size = strip.size();
            let picture = match drawn.as_slice() {
                [one] if strip.count == 1 => rgb_rows(one, size),
                frames => compose(frames, &strip, ground),
            };
            let answer = match picture.and_then(|rgb| png(&rgb, size)) {
                Ok(png) => {
                    info!(
                        "a snapshot of {size} of board `{}`, {} frame(s), taken in {} ms",
                        page.board,
                        strip.count,
                        at.elapsed().as_millis()
                    );
                    Answer::done(SnapshotTaken {
                        png: Bytes(png),
                        width: size.width,
                        height: size.height,
                        revision: page.revision,
                        drawn_at: Some(drawn_at),
                        moments: with_moments
                            .then(|| u32::try_from(page.moments.len()).unwrap_or(u32::MAX)),
                        frames: strip.frames(&page),
                        items: looked,
                    })
                }
                Err(failure) => failure.into(),
            };
            // INTENTIONAL: the client may have stopped waiting; there is nobody left to tell.
            let _ = reply.send(answer);
        });
    if let Err(error) = spawned {
        // The answer's sender went with the thread that could not start, and the call hears that the canvas stopped
        // answering it.
        error!("no thread to write a snapshot on: {error}");
    }
}

/// The frames of a strip, each as it was read back, put together as one picture's pixels as RGB, row by row: each
/// frame at its place ([`Strip::corner`]), and `ground` where none is.
fn compose(frames: &[Vec<u8>], strip: &Strip, ground: [u8; 3]) -> Result<Vec<u8>, Failure> {
    if frames.len() != strip.count as usize {
        return Err(Failure::new(
            Code::Internal,
            format!(
                "a strip of {} frames was read back as {}",
                strip.count,
                frames.len()
            ),
            BUG,
        ));
    }
    let size = strip.size();
    let target = strip.target();
    let line = size.width as usize * 3;
    let mut picture: Vec<u8> = ground
        .iter()
        .copied()
        .cycle()
        .take(line * size.height as usize)
        .collect();
    let row = target.width as usize * 3;
    for (data, index) in frames.iter().zip(0..) {
        let rgb = rgb_rows(data, target)?;
        let (x, y) = strip.corner(index);
        for (from, at) in rgb.chunks_exact(row).zip(y as usize..) {
            let start = at * line + x as usize * 3;
            picture[start..start + row].copy_from_slice(from);
        }
    }
    Ok(picture)
}

/// The PNG of a picture read back at `size`. One whose file would pass [`MAX_CONTENT_BYTES`] is refused, as its
/// answer could not carry it.
#[cfg(test)]
fn encode(data: &[u8], size: Size) -> Result<Vec<u8>, Failure> {
    png(&rgb_rows(data, size)?, size)
}

/// The PNG of a picture of `size` whose pixels are `rgb`, row by row. One whose file would pass [`MAX_CONTENT_BYTES`]
/// is refused, as its answer could not carry it.
fn png(rgb: &[u8], size: Size) -> Result<Vec<u8>, Failure> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(rgb, size.width, size.height, ExtendedColorType::Rgb8)
        .map_err(|error| {
            Failure::new(
                Code::Internal,
                format!("the snapshot could not be written as a PNG: {error}"),
                BUG,
            )
        })?;
    if png.len() > MAX_CONTENT_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the snapshot's PNG is {} bytes, past the {MAX_CONTENT_BYTES} an answer carries",
                png.len()
            ),
            "ask for a smaller size",
        ));
    }
    Ok(png)
}

/// A picture's pixels as RGB, row by row, read from `data` as the GPU copied the image out: each row of the picture's
/// RGBA pixels padded to [`RenderDevice::align_copy_bytes_per_row`]. A board is opaque throughout, so its alpha is
/// left out.
fn rgb_rows(data: &[u8], size: Size) -> Result<Vec<u8>, Failure> {
    let row = size.width as usize * 4;
    let stride = RenderDevice::align_copy_bytes_per_row(row);
    let expected = stride * size.height as usize;
    if data.len() != expected {
        return Err(Failure::new(
            Code::Internal,
            format!(
                "the snapshot was read back as {} bytes, not the {expected} of a {size} picture",
                data.len()
            ),
            BUG,
        ));
    }
    Ok(data
        .chunks_exact(stride)
        .flat_map(|line| {
            line[..row]
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[red, green, blue, _]| [red, green, blue])
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::{Content, HeldContent, Item};

    use super::*;
    use crate::control::tests::TestDir;
    use crate::items;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_window_too_small_to_say_is_taken_at_the_fallback_size_and_a_huge_one_at_the_most_a_side_may_be()
     {
        assert_eq!(
            fitted(1920, 1080),
            Size {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(fitted(0, 0), FALLBACK_SIZE);
        assert_eq!(fitted(1920, 15), FALLBACK_SIZE);
        assert_eq!(
            fitted(16, 16),
            Size {
                width: 16,
                height: 16
            }
        );
        assert_eq!(
            fitted(5000, 4097),
            Size {
                width: Size::MAX,
                height: Size::MAX
            }
        );
    }

    #[test]
    fn a_canvas_rendering_without_a_window_takes_the_size_canvas_render_size_gives_and_refuses_one_that_is_none()
     {
        let with = |value: &'static str| {
            move |name: &str| (name == "CANVAS_RENDER_SIZE").then(|| OsString::from(value))
        };
        assert_eq!(
            WindowlessSize::of_env(|_| None),
            Ok(WindowlessSize(FALLBACK_SIZE))
        );
        assert_eq!(
            WindowlessSize::of_env(with("320x200")),
            Ok(WindowlessSize(Size {
                width: 320,
                height: 200
            }))
        );
        for wrong in ["320", "320x", "+320x200", "15x200", "320x4097", ""] {
            let refused = WindowlessSize::of_env(with(wrong)).unwrap_err();
            assert!(refused.starts_with("CANVAS_RENDER_SIZE: "), "{refused}");
        }
        // Without a window, a picture that names no size takes it.
        let mut world = World::new();
        world.insert_resource(WindowlessSize(Size {
            width: 320,
            height: 200,
        }));
        assert_eq!(
            Look::of_window(&mut world).size,
            Size {
                width: 320,
                height: 200
            }
        );
        assert_eq!(Look::of_window(&mut World::new()).size, FALLBACK_SIZE);
    }

    #[test]
    fn the_readback_lands_with_the_time_it_came_in_microseconds_since_the_epoch() {
        assert_eq!(unix_micros(UNIX_EPOCH), 0);
        assert_eq!(
            unix_micros(UNIX_EPOCH + Duration::from_micros(1_765_400_000_125_000)),
            1_765_400_000_125_000
        );
        assert_eq!(unix_micros(UNIX_EPOCH - Duration::from_secs(1)), 0);
    }

    #[test]
    fn the_textures_of_a_pictures_context_are_freed_and_those_of_the_window_are_kept() {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<EguiManagedTextures>();
        let camera = world.spawn_empty().id();
        let window = world.spawn_empty().id();
        let mut keep = |context: Entity, id: u64| {
            let handle = world.resource_mut::<Assets<Image>>().add(Image::default());
            world.resource_mut::<EguiManagedTextures>().insert(
                (context, id),
                bevy_egui::EguiManagedTexture {
                    handle: handle.clone(),
                    color_image: egui::ColorImage::filled([1, 1], egui::Color32::BLACK),
                },
            );
            handle
        };
        let fonts = keep(camera, 0);
        let image = keep(camera, 1);
        let windows = keep(window, 0);

        free_textures(&mut world, camera);

        let textures = world.resource::<EguiManagedTextures>();
        assert_eq!(textures.keys().copied().collect::<Vec<_>>(), [(window, 0)]);
        let images = world.resource::<Assets<Image>>();
        assert!(!images.contains(&fonts) && !images.contains(&image));
        assert!(images.contains(&windows));
    }

    #[test]
    fn the_loop_runs_a_few_frames_after_a_picture_went_and_then_sleeps() {
        let mut world = World::new();
        let (wake, wakes) = mpsc::channel();
        world.insert_resource(Waker::Headless(wake));
        world.insert_resource(Snapshots {
            release: RELEASE_FRAMES,
            ..Snapshots::default()
        });

        let woken: Vec<usize> = (0..RELEASE_FRAMES + 3)
            .map(|_| {
                advance(&mut world);
                wakes.try_iter().count()
            })
            .collect();

        let expected: Vec<usize> = (0..RELEASE_FRAMES + 3)
            .map(|frame| usize::from(frame < RELEASE_FRAMES))
            .collect();
        assert_eq!(woken, expected);
    }

    #[test]
    fn while_pictures_are_taken_the_window_draws_every_50_ms_and_at_any_other_time_in_every_frame()
    {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert!(window_draws(false, Some(at(0)), at(1)));
        assert!(window_draws(true, None, at(0)));
        assert!(!window_draws(true, Some(at(0)), at(49)));
        assert!(window_draws(true, Some(at(0)), at(50)));
        // A frame that began before the one drawn last, as no clock should give, draws nothing either.
        assert!(!window_draws(true, Some(at(10)), at(0)));

        // In the app: the window's camera, whose context is the person's, and not a picture's.
        let mut world = World::new();
        world.insert_resource(Snapshots {
            release: RELEASE_FRAMES,
            ..Snapshots::default()
        });
        world.insert_resource(Time::<Real>::new(start));
        let window = world.spawn((Camera::default(), PrimaryEguiContext)).id();
        let picture = world.spawn((Camera::default(), SnapshotCamera)).id();
        let pace = world.register_system(pace_the_window);
        let frame = |world: &mut World, ms: u64| {
            world
                .resource_mut::<Time<Real>>()
                .update_with_instant(at(ms));
            world.run_system(pace).unwrap();
            world.get::<Camera>(window).unwrap().is_active
        };
        let drawn: Vec<bool> = [0, 16, 33, 50, 66, 99, 100]
            .into_iter()
            .map(|ms| frame(&mut world, ms))
            .collect();
        assert_eq!(drawn, [true, false, false, true, false, false, true]);
        assert!(world.get::<Camera>(picture).unwrap().is_active);
        // No longer busy: the window draws in the next frame, and in every frame after it.
        world.resource_mut::<Snapshots>().release = 0;
        assert!(frame(&mut world, 101));
        assert!(frame(&mut world, 102));
    }

    #[test]
    fn a_frame_that_skips_the_window_wakes_the_next_and_the_canvas_rests_only_on_one_that_drew_it()
    {
        // The frames as the plugin runs them, while the GPU's copies of the last picture go (canvas #91).
        let mut world = World::new();
        let (wake, wakes) = mpsc::channel();
        world.insert_resource(Waker::Headless(wake));
        world.insert_resource(Snapshots {
            release: RELEASE_FRAMES,
            ..Snapshots::default()
        });
        let start = Instant::now();
        world.insert_resource(Time::<Real>::new(start));
        let window = world.spawn((Camera::default(), PrimaryEguiContext)).id();
        let mut frames = Schedule::default();
        frames.add_systems((advance, pace_the_window).chain());

        let mut rested = None;
        let mut skipped = 0;
        for frame in 0..u64::from(RELEASE_FRAMES) * 2 {
            // A frame every 5 ms, as a picture's frames go.
            world
                .resource_mut::<Time<Real>>()
                .update_with_instant(start + Duration::from_millis(frame * 5));
            frames.run(&mut world);
            let drawn = world.get::<Camera>(window).unwrap().is_active;
            let woke = wakes.try_iter().count() > 0;
            assert!(
                drawn || woke,
                "frame {frame} skipped the window and woke nothing"
            );
            skipped += usize::from(!drawn);
            if !woke {
                rested = Some((frame, drawn));
                break;
            }
        }
        assert!(skipped > 0);
        // It rests once the copies went, on a frame that drew the window.
        assert_eq!(rested, Some((u64::from(RELEASE_FRAMES), true)));
    }

    #[test]
    fn rows_read_back_padded_come_out_whole_and_without_their_padding_or_alpha() {
        // 3 pixels a row is 12 bytes, padded to the 256 the GPU copies rows in.
        let size = Size {
            width: 3,
            height: 2,
        };
        let stride = RenderDevice::align_copy_bytes_per_row(12);
        assert_eq!(stride, 256);
        let mut data = vec![0xEE; stride * 2];
        for (y, line) in data.chunks_exact_mut(stride).enumerate() {
            for x in 0..3 {
                let value = (y * 3 + x) as u8;
                line[x * 4..x * 4 + 4].copy_from_slice(&[value, value + 10, value + 20, 255]);
            }
        }

        let rgb = rgb_rows(&data, size).unwrap();

        assert_eq!(
            rgb,
            [
                0, 10, 20, 1, 11, 21, 2, 12, 22, //
                3, 13, 23, 4, 14, 24, 5, 15, 25,
            ]
        );
        let failure = rgb_rows(&data[1..], size).unwrap_err();
        assert_eq!(failure.code, Code::Internal);
        assert!(failure.message.contains("3x2"), "{}", failure.message);
    }

    #[test]
    fn a_picture_is_written_as_a_png_that_reads_back_as_it_was_drawn() {
        // 64 pixels a row is 256 bytes: rows the GPU copies with no padding.
        let size = Size {
            width: 64,
            height: 20,
        };
        let data: Vec<u8> = (0..64 * 20)
            .flat_map(|pixel: u32| [(pixel % 251) as u8, (pixel % 7) as u8 * 30, 200, 255])
            .collect();

        let png = encode(&data, size).unwrap();

        let read = image::load_from_memory(&png).unwrap().into_rgb8();
        assert_eq!((read.width(), read.height()), (64, 20));
        assert_eq!(read.get_pixel(5, 0).0, [5, 150, 200]);
        assert_eq!(
            read.get_pixel(63, 19).0,
            [(1279 % 251) as u8, (1279 % 7) as u8 * 30, 200]
        );
    }

    /// A world as the app's has it for a call: boards with one board of session `s1`, holding a text and a note,
    /// and, for a canvas with a window, its snapshots.
    fn world_with_board(dir: &TestDir, window: bool) -> World {
        let mut world = World::new();
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let disk = crate::persist::Disk::open(&dir.join("boards"), Duration::ZERO).unwrap();
        let mut boards = Boards::open(disk).unwrap();
        let held = |name: &str, text: &str| {
            items::keep(
                &store,
                &Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id(name),
                    title: None,
                    caption: None,
                    content: Content::Text { text: text.into() },
                },
            )
            .unwrap()
        };
        boards
            .apply(
                &id("s1"),
                &id("plan"),
                crate::boards::document(
                    "The plan",
                    vec![held("text", "a text"), held("note", "a note")],
                    None,
                ),
                false,
            )
            .unwrap();
        world.insert_resource(boards);
        world.insert_resource(store);
        if window {
            world.init_resource::<Snapshots>();
        }
        world
    }

    fn call(session: Option<&str>, board: &str, item: Option<&str>, size: Option<Size>) -> Call {
        Call::new(
            session.map(id),
            Request::Snapshot {
                board: id(board),
                item: item.map(id),
                size,
                moments: None,
                full: false,
                look: false,
            },
        )
    }

    /// A call for a snapshot of session `s1`'s board `board` at `moments`, at `size`.
    fn at_moments(board: &str, size: Option<Size>, moments: serde_json::Value) -> Call {
        Call::new(
            Some(id("s1")),
            Request::Snapshot {
                board: id(board),
                item: None,
                size,
                moments: Some(serde_json::from_value(moments).unwrap()),
                full: false,
                look: false,
            },
        )
    }

    /// Gives session `s1`'s board `plan` of [`world_with_board`] a clock `song` at 60 beats a minute that loops over
    /// 16 beats, or at the tempo its `bpm` gives, a track on it, and the values `bar` and `bpm`; the clock stands at
    /// beat 6, playing.
    fn with_song(world: &mut World, tempo: serde_json::Value) {
        let (s1, plan, song) = (id("s1"), id("plan"), id("song"));
        let items = world
            .resource::<Boards>()
            .find(&s1, &plan)
            .unwrap()
            .items
            .clone();
        let mut document = crate::boards::document("The plan", items, None);
        document.clocks =
            serde_json::from_value(serde_json::json!({"song": {"tempo": tempo, "loop": [0, 16]}}))
                .unwrap();
        document.tracks = serde_json::from_value(serde_json::json!([
            {"clock": "song", "item": "note", "property": "title", "keys": [[0, "Before"], [4, "After"]]}
        ]))
        .unwrap();
        document.state = serde_json::from_value(serde_json::json!({"bar": 0, "bpm": 90})).unwrap();
        let mut boards = world.resource_mut::<Boards>();
        boards.apply(&s1, &plan, document, false).unwrap();
        boards
            .move_clock(
                &s1,
                &plan,
                &song,
                Some(6.0),
                Some(symbios_canvas_protocol::Transport::Play),
                Instant::now(),
            )
            .unwrap();
        boards
            .set_state(
                &s1,
                &plan,
                &serde_json::from_value(serde_json::json!({"bar": 3})).unwrap(),
            )
            .unwrap();
    }

    /// The answer `ask` sent at once, if it sent one.
    fn asked_at_once(world: &mut World, call: &Call) -> Option<Answer> {
        let (reply, answer) = mpsc::channel();
        ask(world, call, reply);
        answer.try_recv().ok()
    }

    fn refusal(answer: Option<Answer>) -> Failure {
        match answer {
            Some(Answer::Failed(failure)) => failure,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn a_canvas_without_a_window_refuses_a_snapshot_and_says_why_once_the_session_is_known() {
        let dir = TestDir::new("snap-headless");
        let mut world = world_with_board(&dir, false);

        let without_session = refusal(asked_at_once(&mut world, &call(None, "plan", None, None)));
        let headless = refusal(asked_at_once(
            &mut world,
            &call(Some("s1"), "plan", None, None),
        ));

        assert_eq!(without_session.code, Code::SessionRequired);
        assert_eq!(headless.code, Code::Internal);
        assert!(
            headless.message.contains("CANVAS_HEADLESS") && !headless.message.contains("yet"),
            "{}",
            headless.message
        );
        assert!(
            headless.hint.contains("canvas restart"),
            "{}",
            headless.hint
        );
    }

    #[test]
    fn a_snapshot_of_a_board_or_item_that_is_not_there_or_of_a_size_out_of_range_is_refused_at_once()
     {
        let dir = TestDir::new("snap-refused");
        let mut world = world_with_board(&dir, true);

        let other_session = refusal(asked_at_once(
            &mut world,
            &call(Some("s2"), "plan", None, None),
        ));
        let no_board = refusal(asked_at_once(
            &mut world,
            &call(Some("s1"), "gone", None, None),
        ));
        let no_item = refusal(asked_at_once(
            &mut world,
            &call(Some("s1"), "plan", Some("gone"), None),
        ));
        let too_small = refusal(asked_at_once(
            &mut world,
            &call(
                Some("s1"),
                "plan",
                None,
                Some(Size {
                    width: 15,
                    height: 800,
                }),
            ),
        ));

        assert_eq!(other_session.code, Code::NoSuchBoard);
        assert_eq!(no_board.code, Code::NoSuchBoard);
        assert_eq!(no_item.code, Code::NoSuchItem);
        assert!(no_item.message.contains("`gone`"), "{}", no_item.message);
        assert_eq!(too_small.code, Code::BadContent);
        assert!(world.resource::<Snapshots>().waiting.is_empty());
    }

    #[test]
    fn a_snapshot_waits_its_turn_with_the_board_as_it_was_asked_for() {
        let dir = TestDir::new("snap-queued");
        let mut world = world_with_board(&dir, true);
        let size = Size {
            width: 640,
            height: 480,
        };

        let board = asked_at_once(&mut world, &call(Some("s1"), "plan", None, Some(size)));
        let item = asked_at_once(&mut world, &call(Some("s1"), "plan", Some("note"), None));
        // The board changes after the pictures were asked for; they show it as it was.
        world
            .resource_mut::<Boards>()
            .remove_item(&id("s1"), &id("plan"), &id("text"))
            .unwrap();

        assert!(board.is_none() && item.is_none(), "answered once taken");
        let snapshots = world.resource::<Snapshots>();
        let [first, second] = [&snapshots.waiting[0], &snapshots.waiting[1]];
        assert_eq!(first.strip.frame, size);
        assert_eq!(first.page.revision, 1);
        let Shows::Board { title, items, .. } = &first.page.shows else {
            panic!("the whole board was asked for");
        };
        assert_eq!(title, "The plan");
        let ids: Vec<&str> = items.iter().map(|held| held.id.as_str()).collect();
        assert_eq!(ids, ["text", "note"]);
        // No window here: the fallback size, at one pixel per point.
        assert_eq!(second.strip.frame, FALLBACK_SIZE);
        assert_eq!(second.look.pixels_per_point, 1.0);
        let Shows::Item(note) = &second.page.shows else {
            panic!("one item was asked for");
        };
        assert_eq!(note.id, id("note"));
        assert!(matches!(note.content, HeldContent::Text { .. }));
    }

    #[test]
    fn a_full_picture_of_a_board_with_a_sized_page_is_drawn_at_the_scale_that_fits_the_page_to_it()
    {
        let dir = TestDir::new("snap-full");
        let mut world = world_with_board(&dir, true);
        let held = world
            .resource::<Boards>()
            .find(&id("s1"), &id("plan"))
            .unwrap()
            .items
            .clone();
        let mut deck = crate::boards::document(
            "The talk",
            held,
            Some(
                serde_json::from_value(serde_json::json!({
                    "pages": [{"item": "text"}, {"item": "note"}], "page": "slide", "size": [1280, 720]
                }))
                .unwrap(),
            ),
        );
        deck.state = [(
            id("slide"),
            symbios_canvas_protocol::StateValue::Number(0.0),
        )]
        .into();
        world
            .resource_mut::<Boards>()
            .apply(&id("s1"), &id("talk"), deck, false)
            .unwrap();
        let full = |board: &str, item: Option<&str>, size: Size| {
            let Request::Snapshot {
                board,
                item,
                size,
                moments,
                ..
            } = call(Some("s1"), board, item, Some(size)).request
            else {
                unreachable!("a snapshot");
            };
            Call::new(
                Some(id("s1")),
                Request::Snapshot {
                    board,
                    item,
                    size,
                    moments,
                    full: true,
                    look: false,
                },
            )
        };
        let size = |width, height| Size { width, height };
        for asked in [
            full("talk", None, size(1920, 1080)),
            full("talk", None, size(1920, 1440)),
            full("talk", None, size(640, 720)),
            full("plan", None, size(1920, 1080)),
            full("talk", Some("note"), size(1920, 1080)),
            call(Some("s1"), "talk", None, Some(size(1920, 1080))),
        ] {
            assert!(asked_at_once(&mut world, &asked).is_none(), "taken");
        }

        let snapshots = world.resource::<Snapshots>();
        let scales: Vec<f32> = snapshots
            .waiting
            .iter()
            .map(|asked| asked.look.pixels_per_point)
            .collect();
        // The page fills the picture on the side it reaches first; a board without a sized page, an item alone and a
        // picture asked for without `full` keep the window's scale, here one pixel a point.
        assert_eq!(scales, [1.5, 1.5, 0.5, 1.0, 1.0, 1.0]);
        let (node, page) = snapshots.waiting[0]
            .page
            .shows
            .full_page()
            .expect("the sized page");
        assert_eq!(page, [1280.0, 720.0]);
        assert!(matches!(
            node.part,
            symbios_canvas_protocol::Part::Pages { .. }
        ));
        assert!(snapshots.waiting[5].page.shows.full_page().is_none());
        // The frame keeps the size asked for: only the scale it is drawn at follows the page.
        assert_eq!(snapshots.waiting[1].strip.frame, size(1920, 1440));
    }

    #[test]
    fn a_snapshot_draws_the_boards_tracks_where_its_clocks_stood_as_it_was_asked_for() {
        let dir = TestDir::new("snap-tracks");
        let mut world = world_with_board(&dir, true);
        let (s1, plan, song) = (id("s1"), id("plan"), id("song"));
        let items = world
            .resource::<Boards>()
            .find(&s1, &plan)
            .unwrap()
            .items
            .clone();
        let mut document = crate::boards::document("The plan", items, None);
        document.clocks =
            serde_json::from_value(serde_json::json!({"song": {"tempo": 60}})).unwrap();
        document.tracks = serde_json::from_value(serde_json::json!([
            {"clock": "song", "item": "note", "property": "title", "keys": [[0, "Before"], [4, "After"]]}
        ]))
        .unwrap();
        let mut boards = world.resource_mut::<Boards>();
        boards.apply(&s1, &plan, document.clone(), false).unwrap();
        boards
            .move_clock(&s1, &plan, &song, Some(6.0), None, Instant::now())
            .unwrap();

        assert!(asked_at_once(&mut world, &call(Some("s1"), "plan", None, None)).is_none());
        // The clock moves on after the picture was asked for; the picture shows it as it stood.
        world
            .resource_mut::<Boards>()
            .move_clock(&s1, &plan, &song, Some(1.0), None, Instant::now())
            .unwrap();
        let page = &world.resource::<Snapshots>().waiting[0].page;
        assert_eq!(page.tracks, document.tracks);
        assert_eq!(page.clocks[&song].now.position, 6.0);
        let Shows::Board { items, .. } = &page.shows else {
            panic!("the whole board");
        };
        let note = items.iter().find(|item| item.id == id("note")).unwrap();
        let controls = Controls::still(&page.values)
            .with_clocks(page.clocks.clone())
            .with_tracks(&page.tracks);
        assert_eq!(controls.title_of(note).as_deref(), Some("After"));
    }

    #[test]
    fn a_moments_page_has_the_moments_values_and_positions_and_the_rest_as_it_stands_now() {
        let dir = TestDir::new("snap-moments");
        let mut world = world_with_board(&dir, true);
        with_song(&mut world, serde_json::json!({"value": "bpm"}));
        let (s1, plan, song) = (id("s1"), id("plan"), id("song"));
        let revision = world
            .resource::<Boards>()
            .find(&s1, &plan)
            .unwrap()
            .revision;
        let moves = world.resource::<Boards>().clock_moves(&s1, &plan, &song);

        let call = at_moments(
            "plan",
            None,
            serde_json::json!([{"clocks": {"song": 2}}, {"clocks": {"song": 20}, "state": {"bpm": 120}}, {"clocks": {"song": -4}}, {}]),
        );
        assert!(asked_at_once(&mut world, &call).is_none());

        let found = world.resource::<Boards>().find(&s1, &plan).unwrap();
        let page = &world.resource::<Snapshots>().waiting[0].page;
        assert_eq!(page.moments.len(), 4);
        let [two, twenty, count_in, now] = [0, 1, 2, 3].map(|index| &page.moments[index]);
        // A position as a seek takes it: as given, wrapped by the loop, or below 0 as a count-in.
        assert_eq!(two.clocks[&song].now.position, 2.0);
        assert_eq!(twenty.clocks[&song].now.position, 4.0);
        assert_eq!(count_in.clocks[&song].now.position, -4.0);
        // Whether it plays is as it is; its tempo follows the moment's values.
        assert!(two.clocks[&song].now.playing && twenty.clocks[&song].now.playing);
        assert_eq!(two.clocks[&song].now.tempo, Some(90.0));
        assert_eq!(twenty.clocks[&song].now.tempo, Some(120.0));
        assert_eq!(twenty.clocks[&song].looped, Some((0.0, 16.0)));
        // The values with the moment's in place, and the rest as they are now.
        assert_eq!(two.values, found.values);
        assert_eq!(
            twenty.values[&id("bpm")],
            symbios_canvas_protocol::StateValue::Number(120.0)
        );
        assert_eq!(
            twenty.values[&id("bar")],
            symbios_canvas_protocol::StateValue::Number(3.0)
        );
        // A moment that gives neither is the board as it stands, its clock where it stood as the call came.
        assert_eq!(now.values, page.values);
        assert_eq!(now.clocks[&song].looped, page.clocks[&song].looped);
        assert!((now.clocks[&song].now.position - page.clocks[&song].now.position).abs() < 1e-9);
        assert_eq!(
            [two, twenty, count_in, now].map(|then| then.words.as_str()),
            ["song 2", "song 20, bpm=120", "song -4", "now"]
        );
        // The tracks follow each moment's position; the board itself is as it was.
        let note = match &page.shows {
            Shows::Board { items, .. } => items.iter().find(|item| item.id == id("note")).unwrap(),
            Shows::Item(_) => panic!("the whole board"),
        };
        let title = |index: usize| {
            let (values, clocks) = page.at(index);
            Controls::still(values)
                .with_clocks(clocks.clone())
                .with_tracks(&page.tracks)
                .title_of(note)
        };
        assert_eq!(title(0).as_deref(), Some("Before"));
        assert_eq!(title(1).as_deref(), Some("After"));
        assert_eq!(title(2).as_deref(), Some("Before"));
        assert_eq!(found.revision, revision);
        assert_eq!(
            found.values[&id("bpm")],
            symbios_canvas_protocol::StateValue::Number(90.0)
        );
        let stands = world
            .resource::<Boards>()
            .clock_now(&s1, &plan, &song, Instant::now())
            .unwrap();
        assert!(stands.playing && stands.position >= 6.0 && stands.tempo == Some(90.0));
        assert_eq!(
            world.resource::<Boards>().clock_moves(&s1, &plan, &song),
            moves
        );
    }

    #[test]
    fn a_strip_lies_in_rows_of_as_many_frames_as_fit_the_widest_picture_each_under_its_band() {
        let size = |width, height| Size { width, height };
        let one = Strip::of(size(640, 400), 22, 1).unwrap();
        assert_eq!(
            (one.band, one.across, one.target(), one.size()),
            (0, 1, size(640, 400), size(640, 400))
        );
        let none = Strip::of(size(640, 400), 22, 0).unwrap();
        assert_eq!(none, one);

        let five = Strip::of(size(800, 200), 22, 5).unwrap();
        assert_eq!((five.across, five.rows()), (5, 1));
        assert_eq!(five.target(), size(800, 222));
        assert_eq!(five.size(), size(4000, 222));
        assert_eq!(five.corner(3), (2400, 0));

        // Three a row at 1280 wide, so sixteen moments take six rows.
        let sixteen = Strip::of(size(1280, 300), 22, 16).unwrap();
        assert_eq!((sixteen.across, sixteen.rows()), (3, 6));
        assert_eq!(sixteen.size(), size(3840, 6 * 322));
        assert_eq!(sixteen.corner(4), (1280, 322));
        assert_eq!(sixteen.corner(15), (0, 5 * 322));

        // One a row at the widest; past the tallest picture, too large.
        let wide = Strip::of(size(4096, 1000), 22, 4).unwrap();
        assert_eq!((wide.across, wide.size()), (1, size(4096, 4088)));
        let tall = Strip::of(size(4096, 1000), 22, 5).unwrap_err();
        assert_eq!(tall.code, Code::TooLarge);
        assert!(tall.message.contains("4096x5110"), "{}", tall.message);
        assert_eq!(
            Strip::of(size(800, 4096), 22, 2).unwrap_err().code,
            Code::TooLarge
        );
        assert_eq!(
            Strip::of(size(800, 4096), 22, 1).unwrap().size(),
            size(800, 4096)
        );

        assert_eq!(band_pixels(1.0), 22);
        assert_eq!(band_pixels(1.5), 33);
        assert_eq!(band_pixels(1.25), 28);
    }

    #[test]
    fn a_strip_is_put_together_frame_by_frame_each_at_its_place_and_says_where_each_is() {
        let strip = Strip::of(
            Size {
                width: 64,
                height: 2,
            },
            1,
            3,
        )
        .unwrap();
        assert_eq!(
            (strip.across, strip.size()),
            (
                3,
                Size {
                    width: 192,
                    height: 3
                }
            )
        );
        // Each frame read back as the GPU copies it: rows of 256 bytes, every pixel the frame's number.
        let frame = |shade: u8| -> Vec<u8> {
            (0..64 * 3)
                .flat_map(|_| [shade, shade, shade, 255])
                .collect()
        };
        let picture = compose(&[frame(10), frame(20), frame(30)], &strip, [1, 2, 3]).unwrap();
        assert_eq!(picture.len(), 192 * 3 * 3);
        let pixel = |x: usize, y: usize| &picture[(y * 192 + x) * 3..(y * 192 + x) * 3 + 3];
        assert_eq!(pixel(0, 0), [10, 10, 10]);
        assert_eq!(pixel(63, 2), [10, 10, 10]);
        assert_eq!(pixel(64, 0), [20, 20, 20]);
        assert_eq!(pixel(191, 2), [30, 30, 30]);
        assert_eq!(
            compose(&[frame(10)], &strip, [1, 2, 3]).unwrap_err().code,
            Code::Internal
        );

        // Five in rows of four leave the second row's rest to the ground.
        let four = Strip::of(
            Size {
                width: 1024,
                height: 1,
            },
            1,
            5,
        )
        .unwrap();
        assert_eq!((four.across, four.rows()), (4, 2));
        let wide = |shade: u8| -> Vec<u8> {
            (0..1024 * 2)
                .flat_map(|_| [shade, shade, shade, 255])
                .collect()
        };
        let picture = compose(
            &[wide(1), wide(2), wide(3), wide(4), wide(5)],
            &four,
            [9, 8, 7],
        )
        .unwrap();
        let at = |x: usize, y: usize| &picture[(y * 4096 + x) * 3..(y * 4096 + x) * 3 + 3];
        assert_eq!(at(5, 3), [5, 5, 5]);
        assert_eq!(at(1024 + 5, 3), [9, 8, 7]);
        assert_eq!(at(4095, 1), [4, 4, 4]);

        let moments = ["song 0", "song 4", "song 8"].map(|words| Then {
            words: words.into(),
            values: State::new(),
            clocks: BTreeMap::new(),
        });
        let page = Page {
            session: id("s1"),
            board: id("plan"),
            revision: 1,
            values: State::new(),
            clocks: BTreeMap::new(),
            tracks: Vec::new(),
            notes: Vec::new(),
            feeds: Feeds::default(),
            sounding: Vec::new(),
            asks_sound: false,
            shows: Shows::Board {
                title: "The plan".into(),
                layout: None,
                items: Vec::new(),
                full: false,
            },
            moments: moments.to_vec(),
        };
        let frames = strip.frames(&page);
        assert_eq!(
            frames
                .iter()
                .map(|frame| (
                    frame.x,
                    frame.y,
                    frame.width,
                    frame.height,
                    frame.band,
                    frame.words.as_str()
                ))
                .collect::<Vec<_>>(),
            [
                (0, 1, 64, 2, 1, "song 0"),
                (64, 1, 64, 2, 1, "song 4"),
                (128, 1, 64, 2, 1, "song 8")
            ]
        );
        assert!(
            Strip::of(
                Size {
                    width: 64,
                    height: 2
                },
                1,
                1
            )
            .unwrap()
            .frames(&page)
            .is_empty()
        );
    }

    #[test]
    fn moments_that_do_not_fit_the_board_or_a_strip_too_large_are_refused_at_once_and_nothing_waits()
     {
        let dir = TestDir::new("snap-moments-refused");
        let mut world = world_with_board(&dir, true);
        with_song(&mut world, serde_json::json!(60));
        // Two frames of 4096x2100, one a row, under their bands, pass 4096 pixels high.
        let size = Some(Size {
            width: 4096,
            height: 2100,
        });

        let refused: Vec<(Code, String)> = [
            at_moments("plan", None, serde_json::json!([])),
            at_moments(
                "plan",
                None,
                serde_json::json!([{}, {"clocks": {"talk": 4}}]),
            ),
            at_moments(
                "plan",
                None,
                serde_json::json!([{"clocks": {"song": 2_000_000}}]),
            ),
            at_moments("plan", None, serde_json::json!([{"state": {"key": "Am"}}])),
            at_moments("plan", None, serde_json::json!([{"state": {"bar": true}}])),
            at_moments("plan", size, serde_json::json!([{}, {}])),
            at_moments("gone", None, serde_json::json!([{"clocks": {"talk": 4}}])),
        ]
        .iter()
        .map(|call| {
            let failure = refusal(asked_at_once(&mut world, call));
            (failure.code, failure.message)
        })
        .collect();

        let codes: Vec<Code> = refused.iter().map(|(code, _)| *code).collect();
        assert_eq!(
            codes,
            [
                Code::BadRequest,
                Code::NoSuchClock,
                Code::BadRequest,
                Code::NoSuchState,
                Code::BadRequest,
                Code::TooLarge,
                Code::NoSuchBoard,
            ]
        );
        for (place, (_, message)) in [
            "moments: ",
            "moments[1].clocks.talk: ",
            "moments[0].clocks.song: ",
            "moments[0].state.key: ",
            "moments[0].state.bar: ",
        ]
        .iter()
        .zip(&refused)
        {
            assert!(message.starts_with(place), "{message}");
        }
        assert!(world.resource::<Snapshots>().waiting.is_empty());
        // One moment of the largest size is one picture of it, and waits its turn.
        assert!(
            asked_at_once(
                &mut world,
                &at_moments(
                    "plan",
                    Some(Size {
                        width: 4096,
                        height: 4096
                    }),
                    serde_json::json!([{}])
                )
            )
            .is_none()
        );
        let waiting = &world.resource::<Snapshots>().waiting[0];
        assert_eq!((waiting.strip.count, waiting.strip.band), (1, 0));
        assert!(waiting.with_moments);
    }
}
