//! The controls the person operates (canvas #41), as a board's page draws them ([`Controls`]): each shows a value of
//! the board's state as it stands, and what the person changes through one in a pass is collected, for the caller to
//! apply to the board's values after the pass, in the same frame ([`crate::boards::Boards::operate`]), with each
//! button pressed, which the caller adds to the session's events ([`crate::ui::take`]). The window's
//! page takes the person's changes and the stand-in's page those of the stand-in in the person's place; a snapshot's
//! page draws the controls as they stand and takes none.
//!
//! An item's `do` (canvas #42) is collected too, as a list of actions to run after the pass ([`crate::actions::Run`]):
//! a button's as it is pressed, in place of its press; a field's as the person presses the key that sends, Enter in a
//! field of one line and Ctrl+Enter in one of several; and another item's as the person clicks it
//! ([`Controls::clickable`]), with, on an image, the pixel of the stored image the click fell on ([`pixel_at`],
//! canvas #18), and on a drawing, the spot in the drawing's units and the shape it fell on ([`Surface`], canvas
//! #48). So are the actions of the keys the board binds, pressed while no widget has the keyboard
//! ([`Controls::press_keys`]), and those of a styled text's link, as the person clicks a span that names it, in place
//! of the item's `do` ([`Controls::links`], canvas #44).
//!
//! An item's live properties (canvas #42) are read here as well, with the values as the pass has them: whether an
//! item or a layout's node is drawn ([`Controls::shows`]), its title and caption, whether it is marked
//! ([`Controls::marked`]), and a control's label and whether it is enabled. A `shown`, an `enabled` or a `mark` that
//! gives no value holds as false does ([`Guard`]), and live words keep to the cap of an item's own
//! ([`MAX_LABEL_BYTES`]). A control not enabled is drawn greyed and takes no input, and the
//! items not drawn and the controls not enabled are noted, for the stand-in to say why a step cannot reach them
//! ([`Drawn::hidden`], [`Drawn::disabled`], [`Drawn::no_value`]).
//!
//! A slider shows its value within its range without changing it, and a move sets a value within the range, on the
//! step counted from `min`; a number keeps to its range and step as well ([`Range`]), and takes a number typed into it
//! whole, as Enter is pressed or the box is left, never a part of it typed so far.
//!
//! The board's notes (canvas #19) are read here too, by the item they are on, for the page to draw their pins and
//! badges ([`Controls::with_notes`]); and while the person picks a spot for a note in the window, a click on an item
//! picks it, and runs nothing ([`Controls::pickable`]).
//!
//! So are the board's feeds (canvas #45), by the feed item whose entries they are, with the board's session, which the
//! field of a feed with `chat` names ([`Controls::with_feeds`]); the lines the person sends in such a field in a pass
//! are collected as well ([`Drawn::said`]), for the caller to keep as the feed's entries after the pass.
//!
//! So are the board's clocks (canvas #49), as they stood as the pass began: an expression reads where a clock stands
//! and whether it plays, and a transport control plays and pauses its clock with one button, shows its position to one
//! decimal, and seeks it with a slider over its `range`, or the clock's loop without one ([`Controls::with_clocks`]).
//! What the person does with a transport is collected ([`Drawn::moved`]), for the caller to move the clock after the
//! pass; it is no event, as a slider's move is not.
//!
//! So are the board's tracks (canvas #50), each at its clock's position as the pass began ([`Controls::with_tracks`]):
//! a track's value takes the place of the live property it moves, or of the item's own, wherever the page reads it,
//! for an item, a layout's node and a pages node's page; and the values a drawing's tracks give are worked out for
//! its paint ([`Controls::moved`]). And the board's transitions, with the time of the pass
//! ([`Controls::with_transitions`]), on the window's page only: a snapshot and the stand-in draw a transition as it
//! ends ([`crate::shown`]).
//!
//! So are the board's 3D views (canvas #22), each the camera of a scene as the pass has it ([`Controls::scene`]): a
//! field that names a value of the board's state reads it and the person's orbit, pan and zoom set it, as a slider's
//! move does, while a field given as a number, or left out, is turned in the window alone, kept in the egui context
//! while the camera stays as it was put. The plain wheel zooms a view only from a press on it until the pointer leaves
//! it, and scrolls the board before; Ctrl and the wheel, and a pinch, always zoom it ([`Hand`]).
//!
//! And how the board stands with the agent of its session (canvas #46), on the window's page and the stand-in's, not
//! on a snapshot's: the mark of each item whose latest send waits or was just read, and whether each of the person's
//! entries and notes was read ([`Controls::with_heard`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bevy_egui::egui;
use symbios_canvas_protocol::action::{CANVAS_KEYS, key_binding};
use symbios_canvas_protocol::clock::ClockNow;
use symbios_canvas_protocol::control::{
    Button, Choice, ChoiceStyle, Field, Number, Slider, Toggle, TransportControl, shown,
};
use symbios_canvas_protocol::scene::{self, CAMERA_FIELDS, Pose};
use symbios_canvas_protocol::sound::SoundTransport;
use symbios_canvas_protocol::track::{KeyValue, Sample, Track, Transition};
use symbios_canvas_protocol::{
    Action, CameraAt, CameraField, CameraValue, Control, Expression, HeldContent, HeldItem, Id,
    Keys, Live, MAX_LABEL_BYTES, Node, Point, SceneCamera, State, StateValue,
};

use crate::actions::{Run, Trigger};
use crate::draw::{Motion, Moved, Moves, Placed};
use crate::feeds::{Feed, Feeds};
use crate::heard::{Heard, Mark, Owned};
use crate::notes::{Note, Spot};
use crate::shown::{SHOWN_LABEL_CHARS, cut};
use crate::styled::Linked;

/// The room a slider leaves beside it for its value, in points.
const VALUE_ROOM: f32 = 72.0;

/// The narrowest and the widest a slider is drawn, in points.
const SLIDER_WIDTH: (f32, f32) = (100.0, 480.0);

/// The most decimals a value on a step keeps: more than a 64-bit float tells apart.
const MOST_DECIMALS: usize = 15;

/// The controls of one board's page in one pass: the values they show, what they changed in the pass, and where each
/// was drawn.
pub struct Controls<'v> {
    /// The board's values as the pass began.
    values: &'v State,
    /// The starting values the board's state declares, which a 3D view's camera goes back to; none on a page drawn
    /// without them.
    starts: Option<&'v State>,
    /// Whether what the controls change counts: on the window's page and the stand-in's, not on a snapshot's.
    live: bool,
    /// What sets the board's widgets apart from those of other boards in the same egui context, so that a field's
    /// focus stays with its own board.
    salt: egui::Id,
    /// The values the controls changed in the pass, by name: later controls in the pass show them already.
    changed: State,
    /// The buttons pressed in the pass, in order.
    pressed: Vec<Press>,
    /// The keys the board binds, whose actions a key pressed in the pass runs; none for a page that takes no keys.
    keys: Option<&'v Keys>,
    /// Whether the page is drawn in the full view (canvas #52), where Escape is the canvas's, which leaves it, and so
    /// runs no binding of the board.
    full: bool,
    /// The lists of actions set off in the pass, in order: items' `do` and keys'.
    runs: Vec<Run>,
    /// Where each control was drawn in the pass, by its item's id, and each other item with a `do`: an image's own
    /// place for an image.
    places: HashMap<Id, Place>,
    /// Where each item was drawn in the pass, controls and the rest alike, by its id.
    items: HashMap<Id, Place>,
    /// Where each link of a styled text was drawn in the pass, by its item's id and its name ([`Controls::links`]).
    links: HashMap<(Id, Id), Place>,
    /// The controls a press at the pointer would reach in the pass, by their items' ids ([`reaches`]).
    pointed: HashSet<Id>,
    /// The links a press at the pointer would reach in the pass, by their items' ids and their names.
    pointed_links: HashSet<(Id, Id)>,
    /// The items not drawn in the pass, as their `shown`, or a node's they are in, is false or gives no value, by
    /// their ids.
    hidden: HashSet<Id>,
    /// The controls drawn in the pass that are not enabled, as their `enabled` is false or gives no value, by their
    /// items' ids.
    disabled: HashSet<Id>,
    /// The items of `hidden` and `disabled` whose `shown` or `enabled`, or a node's `shown`, gave no value.
    no_value: HashSet<Id>,
    /// The board's notes on items, by the item they are on, oldest first; none on a page drawn without them.
    notes: HashMap<&'v Id, Vec<&'v Note>>,
    /// Whether the person is picking a spot for a note, in the window: a click on an item picks it.
    picking: bool,
    /// The spot the person picked in the pass, or the place of a note's pin or badge the person clicked.
    picked: Option<Spot>,
    /// Where each image was drawn in the pass, its picture's own place with its size in pixels, by its item's id, and
    /// whether its picture was there.
    images: HashMap<Id, (Place, bool)>,
    /// Where each 3D view was drawn in the pass, its own place within its item's, by its item's id.
    views: HashMap<Id, Place>,
    /// The board's session, which a feed's field names; none on a page drawn without feeds.
    session: Option<&'v Id>,
    /// The board's feeds, by their items' ids; none on a page drawn without them.
    feeds: Option<&'v Feeds>,
    /// The lines sent in the pass in the fields of feeds, in order, each with its feed's id.
    said: Vec<(Id, String)>,
    /// How the board stands with the agent of its session; none on a page that does not show it, as a snapshot's.
    heard: Option<&'v Heard>,
    /// The board's clocks as they stood as the pass began, by name; none on a page drawn without them.
    clocks: BTreeMap<Id, ClockShown>,
    /// What the person did with the transports in the pass, in order, each with its clock.
    moved: Vec<(Id, ClockMove)>,
    /// The board's tracks, by what they move; none on a page drawn without them.
    tracks: Tracked<'v>,
    /// The board's transitions, by what they ease, with the time of the pass, in seconds of the system clock; none
    /// on a page that draws each as it ends, as a snapshot's and the stand-in's.
    transitions: Option<(Eases<'v>, f64)>,
    /// The board's sound items that play as the pass began, by their ids (canvas #30): their buttons stop them, and a
    /// `sounding` reads them; none on a page drawn without them.
    sounding: HashSet<Id>,
    /// Where the board's "Allow sound here" was drawn in the pass, when it was ([`Controls::allow_sound`]), and
    /// whether a press at the pointer would reach it.
    allow: Option<(Place, bool)>,
    /// Whether the person, or the stand-in, pressed "Allow sound here" in the pass.
    allowed: bool,
}

/// A board's tracks, by what they move: an item's property, a node's, and the shapes of each item's drawing, with
/// the motion its drawing is made ready for ([`Motion`]).
#[derive(Default, Clone)]
struct Tracked<'v> {
    items: HashMap<&'v Id, Vec<&'v Track>>,
    nodes: HashMap<&'v Id, Vec<&'v Track>>,
    shapes: HashMap<&'v Id, (Arc<Motion>, Vec<&'v Track>)>,
}

/// A board's transitions, by the item's or the node's id and the property they ease.
#[derive(Default)]
struct Eases<'v> {
    items: HashMap<(&'v Id, &'v str), &'v Transition>,
    nodes: HashMap<(&'v Id, &'v str), &'v Transition>,
}

/// A clock of the board as a page shows it: where it stands, and the beats a transport's slider seeks over when the
/// transport gives no `range`, its loop's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockShown {
    /// Where it stands, whether it plays and its tempo.
    pub now: ClockNow,
    /// Its loop, `(from, to)`; none when it has none.
    pub looped: Option<(f64, f64)>,
}

/// What the person did with a transport control in a pass ([`Drawn::moved`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClockMove {
    /// Pressed its button: a playing clock pauses, and a paused one plays.
    Toggle,
    /// Moved its slider: the clock goes to the position, in beats, playing or paused as it was.
    Seek(f64),
}

/// What a guard, a live `shown`, `enabled` or `mark`, gives in a pass ([`Controls::shows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// It gives true, or there is none: the item or the node is drawn, the control enabled.
    Holds,
    /// It gives false.
    False,
    /// It gives no value ([`Expression::eval`]), and holds as false does: an expression that cannot be worked out
    /// never shows what it guards, nor lets it take input.
    NoValue,
}

impl Guard {
    /// Whether what it guards is drawn, or takes input.
    pub fn holds(self) -> bool {
        self == Self::Holds
    }
}

/// Where a control, or an item, was drawn: its rect, and the part of it that shows, inside what the page shows of
/// itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The control's rect, in points: a slider's track, a number's box, a field's box, a choice's options together;
    /// or an item's, its title and caption with it, as wide as the room it was drawn in; or, for an image with a
    /// `do`, among the controls' places, the image as it is drawn, so that a spot of it is a spot of the image.
    pub rect: egui::Rect,
    /// The part of it in sight; empty when none is.
    pub seen: egui::Rect,
    /// For an image with a `do`, among the controls' places, its width and height in pixels, as its item gives them,
    /// so that a spot the stand-in names is the centre of one of its pixels; none for any other place.
    pub pixels: Option<[u32; 2]>,
}

impl Place {
    /// The place of `rect` drawn in a `ui` whose clip is `clip`.
    fn of(rect: egui::Rect, clip: egui::Rect) -> Self {
        let seen = rect.intersect(clip);
        let seen = if seen.is_positive() {
            seen
        } else {
            egui::Rect::NOTHING
        };
        Self {
            rect,
            seen,
            pixels: None,
        }
    }
}

/// What of an item a click falls on, for where it tells the click fell ([`Controls::clickable`]): an image's picture,
/// at its place, and whether it was there to draw; or a drawing, as the pass drew it.
pub enum Surface<'a> {
    /// An image's picture.
    Image {
        /// Where it is drawn.
        place: egui::Rect,
        /// Whether its picture was there: not while it is loading, nor when it failed.
        ready: bool,
    },
    /// A drawing.
    Drawing(&'a Placed),
}

/// A button pressed, as its event says it ([`crate::events::Happened::Press`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    /// The button's item.
    pub item: Id,
    /// The button's label as it was drawn: its live `label`'s when it has one, or as the board's document gives it.
    pub label: String,
}

/// What the controls of a page did in a pass ([`Controls::finish`]).
pub struct Drawn {
    /// The values they changed, by name.
    pub changed: State,
    /// The buttons pressed, in order.
    pub pressed: Vec<Press>,
    /// The lists of actions set off, in order: items' `do` and keys'.
    pub runs: Vec<Run>,
    /// Where each was drawn, by its item's id, and each other item with a `do`, which a click reaches as a control:
    /// for an image, the image as it is drawn, without its title and caption, so that the stand-in's spot of it is a
    /// spot of the image.
    pub places: HashMap<Id, Place>,
    /// Where each item of the page was drawn, controls and the rest alike, by its id.
    pub items: HashMap<Id, Place>,
    /// Where each link of a styled text was drawn, by its item's id and its name: the first character in sight of the
    /// spans that name it, so that the stand-in clicks it as the person would ([`Controls::links`]).
    pub links: HashMap<(Id, Id), Place>,
    /// The controls a press at the pointer would reach, by their items' ids: those the pointer is over with nothing
    /// drawn over them that a press would reach in their place ([`reaches`]).
    pub pointed: HashSet<Id>,
    /// The links a press at the pointer would reach, by their items' ids and their names, as for `pointed`.
    pub pointed_links: HashSet<(Id, Id)>,
    /// The items not drawn, as their `shown`, or that of a layout's node they are in, is false or gives no value, by
    /// their ids.
    pub hidden: HashSet<Id>,
    /// The controls drawn greyed, as their `enabled` is false or gives no value, which take no input, by their
    /// items' ids.
    pub disabled: HashSet<Id>,
    /// The items of `hidden` and `disabled` that are so as their `shown` or `enabled`, or a node's `shown`, gave no
    /// value rather than false ([`Guard::NoValue`]).
    pub no_value: HashSet<Id>,
    /// The spot the person picked for a note: an item, or a pixel of an image, clicked while picking
    /// ([`Controls::pickable`]), or the place of a note's pin or badge clicked.
    pub picked: Option<Spot>,
    /// Where each image was drawn, its picture's own place with its size in pixels ([`Place::pixels`]), by its item's
    /// id, and whether its picture was there, for the stand-in's note at a spot of it.
    pub images: HashMap<Id, (Place, bool)>,
    /// Where each 3D view was drawn, its own place within its item's, by its item's id: where the stand-in's `scroll`
    /// turns the wheel over it (canvas #22).
    pub views: HashMap<Id, Place>,
    /// The lines sent in the fields of feeds, in order, each with its feed's id: the person's in the window, or the
    /// stand-in's ([`Controls::say`]).
    pub said: Vec<(Id, String)>,
    /// What was done with the transports, in order, each with its clock: the caller moves the clocks after the pass,
    /// and makes no event of it ([`crate::ui::move_clocks`]).
    pub moved: Vec<(Id, ClockMove)>,
    /// Where the board's "Allow sound here" was drawn, when the page drew it, and whether a press at the pointer
    /// would reach it (canvas #30).
    pub allow: Option<(Place, bool)>,
    /// Whether it was pressed: the caller allows sound on the board after the pass
    /// ([`crate::sound::Sounds::allow`]).
    pub allowed: bool,
}

impl<'v> Controls<'v> {
    /// The controls of a page whose changes count, as the window's and the stand-in's do, showing `values`; `salt`
    /// names the board, so that its widgets keep apart from other boards' in the same egui context.
    pub fn live(values: &'v State, salt: egui::Id) -> Self {
        Self {
            values,
            starts: None,
            live: true,
            salt,
            changed: State::new(),
            pressed: Vec::new(),
            keys: None,
            full: false,
            runs: Vec::new(),
            places: HashMap::new(),
            items: HashMap::new(),
            links: HashMap::new(),
            pointed: HashSet::new(),
            pointed_links: HashSet::new(),
            hidden: HashSet::new(),
            disabled: HashSet::new(),
            no_value: HashSet::new(),
            notes: HashMap::new(),
            picking: false,
            picked: None,
            images: HashMap::new(),
            views: HashMap::new(),
            session: None,
            feeds: None,
            said: Vec::new(),
            heard: None,
            clocks: BTreeMap::new(),
            moved: Vec::new(),
            tracks: Tracked::default(),
            transitions: None,
            sounding: HashSet::new(),
            allow: None,
            allowed: false,
        }
    }

    /// The controls of a page that takes no input, as a snapshot's: they show `values`, and change nothing.
    pub fn still(values: &'v State) -> Self {
        Self {
            live: false,
            ..Self::live(values, egui::Id::new("still"))
        }
    }

    /// The controls, which bring a 3D view's camera that names values of the board's state back to `starts`, the
    /// starting values the board's state declares ([`Controls::scene`]).
    pub fn with_starts(self, starts: &'v State) -> Self {
        Self {
            starts: Some(starts),
            ..self
        }
    }

    /// The controls, which take as well the keys `keys` binds, pressed while no widget has the keyboard
    /// ([`Controls::press_keys`]).
    pub fn with_keys(self, keys: &'v Keys) -> Self {
        Self {
            keys: Some(keys),
            ..self
        }
    }

    /// The controls of a page drawn in the full view (canvas #52) when `full` says so, where Escape is the canvas's,
    /// which leaves the view: it runs none of the keys the board binds ([`Controls::press_keys`]).
    pub fn in_full_view(self, full: bool) -> Self {
        Self { full, ..self }
    }

    /// The controls, which show the board's `notes` on its items, as pins and badges, as the page draws them.
    pub fn with_notes(self, notes: &'v [Note]) -> Self {
        let mut by_item: HashMap<&'v Id, Vec<&'v Note>> = HashMap::new();
        for note in notes {
            if let Some(item) = &note.item {
                by_item.entry(item).or_default().push(note);
            }
        }
        Self {
            notes: by_item,
            ..self
        }
    }

    /// The controls, which show the board's `feeds`, each feed's entries, and name `session` in the field of a feed
    /// with `chat` ([`crate::feeds::draw`]).
    pub fn with_feeds(self, session: &'v Id, feeds: &'v Feeds) -> Self {
        Self {
            session: Some(session),
            feeds: Some(feeds),
            ..self
        }
    }

    /// The controls, which show how the board stands with the agent of its session, `heard`: each item's mark, and
    /// whether each of the person's entries was read ([`crate::heard`]). Only the window's page and the stand-in's
    /// show it, never a snapshot's.
    pub fn with_heard(self, heard: &'v Heard) -> Self {
        Self {
            heard: Some(heard),
            ..self
        }
    }

    /// The controls, which show the board's `clocks` as they stood as the pass began: to the expressions that read
    /// them, and on the transports.
    pub fn with_clocks(self, clocks: BTreeMap<Id, ClockShown>) -> Self {
        Self { clocks, ..self }
    }

    /// The controls, which show the board's `tracks`, each at the position its clock stood at as the pass began
    /// ([`Controls::with_clocks`]): a track's value takes the place of the property it moves.
    pub fn with_tracks(self, tracks: &'v [Track]) -> Self {
        let mut tracked = Tracked::default();
        let mut shapes: HashMap<&'v Id, Vec<&'v Track>> = HashMap::new();
        for track in tracks {
            match (&track.item, &track.shape, &track.node) {
                (Some(item), Some(_), None) => shapes.entry(item).or_default().push(track),
                (Some(item), None, None) => tracked.items.entry(item).or_default().push(track),
                (None, None, Some(node)) => tracked.nodes.entry(node).or_default().push(track),
                _ => {}
            }
        }
        tracked.shapes = shapes
            .into_iter()
            .filter_map(|(item, tracks)| {
                let motion = Motion::of(tracks.iter().copied())?;
                Some((item, (Arc::new(motion), tracks)))
            })
            .collect();
        Self {
            tracks: tracked,
            ..self
        }
    }

    /// The controls, which ease the properties the board's `transitions` name as they change, by the time `now`, the
    /// pass's, in seconds of the system clock: egui's input time, which bevy_egui takes from Bevy's real time
    /// ([`crate::shown`]).
    pub fn with_transitions(self, transitions: &'v [Transition], now: f64) -> Self {
        let mut eases = Eases::default();
        for transition in transitions {
            let property = transition.property.as_str();
            match (&transition.item, &transition.node) {
                (Some(item), None) => {
                    eases.items.insert((item, property), transition);
                }
                (None, Some(node)) => {
                    eases.nodes.insert((node, property), transition);
                }
                _ => {}
            }
        }
        Self {
            transitions: Some((eases, now)),
            ..self
        }
    }

    /// Controls for what leaves the page in a transition ([`crate::shown`]): they show what these show, with the
    /// values as the pass began, and take nothing, as a snapshot's do.
    pub fn leaving(&self) -> Controls<'v> {
        Controls {
            live: false,
            notes: self.notes.clone(),
            session: self.session,
            feeds: self.feeds,
            clocks: self.clocks.clone(),
            tracks: self.tracks.clone(),
            ..Controls::live(self.values, self.salt)
        }
    }

    /// The transition that eases `property` of the item `item`, with the time of the pass; none on a page that draws
    /// transitions as they end.
    pub fn item_transition(&self, item: &Id, property: &str) -> Option<(&'v Transition, f64)> {
        let (eases, now) = self.transitions.as_ref()?;
        Some((*eases.items.get(&(item, property))?, *now))
    }

    /// The transition that eases `property` of `node`, as [`Controls::item_transition`] gives an item's.
    pub fn node_transition(&self, node: &Node, property: &str) -> Option<(&'v Transition, f64)> {
        let (eases, now) = self.transitions.as_ref()?;
        Some((*eases.nodes.get(&(node.id.as_ref()?, property))?, *now))
    }

    /// What `track` gives at the position its clock stood at as the pass began; none for a clock the page lacks.
    fn sampled(&self, track: &'v Track) -> Option<Sample<'v>> {
        track.sample(self.clocks.get(&track.clock)?.now.position)
    }

    /// What the track that moves `property` of `tracks`' target gives in the pass, when one does.
    fn tracked(&self, tracks: Option<&Vec<&'v Track>>, property: &str) -> Option<Sample<'v>> {
        let track = tracks?.iter().find(|track| track.property == property)?;
        self.sampled(track)
    }

    /// What the track that moves `property` of the item `item` gives in the pass, as a value of the board's state:
    /// true or false, or a string, which a track gives a step at a time.
    fn item_value(&self, item: &Id, property: &str) -> Option<StateValue> {
        match self.tracked(self.tracks.items.get(item), property)? {
            Sample::At(KeyValue::Bool(value)) => Some(StateValue::Bool(*value)),
            Sample::At(KeyValue::Text(text)) => Some(StateValue::Text(text.clone())),
            _ => None,
        }
    }

    /// Whether the track that moves `property` of the item `item` gives true; none without such a track.
    fn item_flag(&self, item: &Id, property: &str) -> Option<bool> {
        match self.item_value(item, property)? {
            StateValue::Bool(value) => Some(value),
            _ => None,
        }
    }

    /// The words the track that moves `property` of the item `item` gives; none without such a track.
    fn item_words(&self, item: &Id, property: &str) -> Option<String> {
        match self.item_value(item, property)? {
            StateValue::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The motion the drawing of the item `item` is made ready for: what the board's tracks move of it; none when no
    /// track moves a shape of it.
    pub fn motion_of(&self, item: &Id) -> Option<Arc<Motion>> {
        self.tracks
            .shapes
            .get(item)
            .map(|(motion, _)| Arc::clone(motion))
    }

    /// The values the tracks that move the drawing of the item `item` give in the pass, in the order of `motion`, the
    /// motion the drawing was made ready for: none for a slot no track of the board moves now.
    pub fn moved(&self, item: &Id, motion: &Motion) -> Vec<Option<Moved>> {
        let Some((_, tracks)) = self.tracks.shapes.get(item) else {
            return vec![None; motion.0.len()];
        };
        motion
            .0
            .iter()
            .map(|slot| {
                let track = tracks.iter().find(|track| {
                    track.shape.as_ref() == Some(&slot.shape)
                        && Moves::of(&track.property) == Some(slot.moves)
                })?;
                Moved::of(self.sampled(track)?)
            })
            .collect()
    }

    /// The mark the item `item` shows of its latest send, on a page that shows how the board stands with its agent.
    pub fn mark_of(&self, item: &Id) -> Option<Mark> {
        self.heard?.marks.get(item).copied()
    }

    /// What `owned`, an entry or a note of the person's or the stand-in's that keeps the number of its event `event`,
    /// says of itself, "sent" or "read", on a page that shows how the board stands with its agent, while the log keeps
    /// that event as its own; none otherwise, and on another page.
    pub fn receipt(&self, event: u64, owned: &Owned) -> Option<&'static str> {
        self.heard?.receipt(event, owned)
    }

    /// Where the control of the item `item`, or the item's own place that a click reaches, was drawn in the pass so
    /// far.
    pub fn control_rect(&self, item: &Id) -> Option<egui::Rect> {
        self.places.get(item).map(|place| place.rect)
    }

    /// The board's session, on a page drawn with its feeds.
    pub fn session(&self) -> Option<&'v Id> {
        self.session
    }

    /// The entries of the feed `item`; none for a feed that has none yet, or on a page drawn without feeds.
    pub fn feed(&self, item: &Id) -> Option<&'v Feed> {
        self.feeds.and_then(|feeds| feeds.get(item))
    }

    /// Notes the line `line` sent in the field of the feed `item`, on a page that takes input.
    pub fn say(&mut self, item: &Id, line: String) {
        if self.live {
            self.said.push((item.clone(), line));
        }
    }

    /// Notes where the field of the feed `item` was drawn, which answered `response`, in a `ui` whose clip is `clip`,
    /// as a control's place, and whether a press at the pointer reaches it: the stand-in's `chat` step clicks into it
    /// there.
    pub fn field_placed(&mut self, item: &Id, response: &egui::Response, clip: egui::Rect) {
        self.places
            .insert(item.clone(), Place::of(response.rect, clip));
        if reaches(response) {
            self.pointed.insert(item.clone());
        }
    }

    /// The controls, while the person is picking a spot for a note in the window, or not ([`Controls::pickable`]).
    pub fn picking(self, picking: bool) -> Self {
        Self { picking, ..self }
    }

    /// What the controls changed in the pass, and where each was drawn.
    pub fn finish(self) -> Drawn {
        Drawn {
            changed: self.changed,
            pressed: self.pressed,
            runs: self.runs,
            places: self.places,
            items: self.items,
            links: self.links,
            pointed: self.pointed,
            pointed_links: self.pointed_links,
            hidden: self.hidden,
            disabled: self.disabled,
            no_value: self.no_value,
            picked: self.picked,
            images: self.images,
            views: self.views,
            said: self.said,
            moved: self.moved,
            allow: self.allow,
            allowed: self.allowed,
        }
    }

    /// The controls, which show the sound items of `sounding` as they play: their buttons stop them, and a `sounding`
    /// reads them as true (canvas #30).
    pub fn with_sounding(self, sounding: impl IntoIterator<Item = Id>) -> Self {
        Self {
            sounding: sounding.into_iter().collect(),
            ..self
        }
    }

    /// Draws the line that asks the person to allow sound on the board, under its title, as a board that tried to play
    /// a sound before they did shows it: "This board tried to play a sound.", and the button "Allow sound here", whose
    /// press the caller takes after the pass ([`Drawn::allowed`]). Its place is noted, for the stand-in's `allow` step.
    pub fn allow_sound(&mut self, ui: &mut egui::Ui) {
        let response = ui
            .horizontal_wrapped(|ui| {
                ui.label("This board tried to play a sound.");
                ui.button("Allow sound here")
            })
            .inner;
        if self.live && response.clicked() {
            self.allowed = true;
        }
        self.allow = Some((Place::of(response.rect, ui.clip_rect()), reaches(&response)));
    }

    /// A sound item (canvas #30): one button that plays it, "Play", or stops it while it plays, "Stop", then
    /// `label`, then its length, `secs` as m:ss.s, quieter. A press runs a `sound` action that flips it, as the item's
    /// own, which allows sound on the board when the person or the stand-in pressed it ([`crate::sound`]). It is noted
    /// where it was drawn, as a control is, so that the stand-in presses it as the person would.
    pub fn sound(&mut self, ui: &mut egui::Ui, item: &HeldItem, label: Option<&str>, secs: f64) {
        let playing = self.sounding.contains(&item.id);
        let response = ui
            .horizontal(|ui| {
                let response = ui.button(if playing { "Stop" } else { "Play" });
                if let Some(label) = label.filter(|label| !label.is_empty()) {
                    ui.label(cut(label, SHOWN_LABEL_CHARS));
                }
                ui.label(egui::RichText::new(length(secs)).weak());
                response
            })
            .inner;
        if self.live && response.clicked() {
            self.runs.push(Run {
                trigger: Trigger::Item {
                    item: item.id.clone(),
                    label: label.map(str::to_owned),
                    point: None,
                    shape: None,
                    link: None,
                },
                actions: vec![Action::Sound {
                    item: item.id.clone(),
                    transport: SoundTransport::Toggle,
                }],
            });
        }
        // The button's own place, so that the stand-in's click at its centre presses it.
        self.places
            .insert(item.id.clone(), Place::of(response.rect, ui.clip_rect()));
        if reaches(&response) {
            self.pointed.insert(item.id.clone());
        }
    }

    /// Whether the page takes input: the window's and the stand-in's, not a snapshot's.
    pub fn takes_input(&self) -> bool {
        self.live
    }

    /// The board's notes on `item`, oldest first.
    pub fn notes_on(&self, item: &Id) -> &[&'v Note] {
        self.notes.get(item).map_or(&[], Vec::as_slice)
    }

    /// Notes the spot the person picked, or the place of a note's pin or badge the person clicked.
    pub fn pick(&mut self, spot: Spot) {
        self.picked = Some(spot);
    }

    /// Notes where the image item `item` was drawn in the pass: its picture's own place `place`, of `size` pixels, in a
    /// `ui` whose clip is `clip`, and whether its picture was there.
    pub fn imaged(
        &mut self,
        item: &Id,
        (place, clip): (egui::Rect, egui::Rect),
        size: [u32; 2],
        ready: bool,
    ) {
        let place = Place {
            pixels: Some(size),
            ..Place::of(place, clip)
        };
        self.images.insert(item.clone(), (place, ready));
    }

    /// What sets the board's widgets apart from those of other boards in the same egui context.
    pub fn salt(&self) -> egui::Id {
        self.salt
    }

    /// Notes where the item `item` was drawn in the pass, its rect `rect` in a `ui` whose clip is `clip`.
    pub fn placed(&mut self, item: &Id, rect: egui::Rect, clip: egui::Rect) {
        self.items.insert(item.clone(), Place::of(rect, clip));
    }

    /// The number `node`, a `pages` node turning on the value `name`, shows the page of in the pass: its track's,
    /// when a track moves its `page`, or the number `name` holds; none when it holds no number.
    pub fn page_number(&self, node: &Node, name: &Id) -> Option<f64> {
        let tracks = node.id.as_ref().and_then(|id| self.tracks.nodes.get(id));
        match self.tracked(tracks, "page") {
            Some(Sample::At(KeyValue::Number(number))) => Some(*number),
            Some(Sample::Between(KeyValue::Number(from), KeyValue::Number(to), t)) => {
                Some(from + (to - from) * t)
            }
            _ => self.number_of(name),
        }
    }

    /// The value of `expression` with the values as the pass has them: as a control changed them earlier in the
    /// pass, or as they were; and the board's clocks as they stood as the pass began; borrowed where it can be
    /// ([`Expression::evaluate_with`]). None when it has none.
    fn eval<'e>(&'e self, expression: &'e Expression) -> Option<Cow<'e, StateValue>> {
        expression.evaluate_with(
            &|name| self.value(name),
            &|clock| self.clocks.get(clock).map(|shown| shown.now),
            &|item| Some(self.sounding.contains(item)),
        )
    }

    /// The text `expression` gives, when there is one and it gives text: borrowed where it can be, as a value of the
    /// board's is.
    pub fn live_text<'e>(&'e self, expression: Option<&'e Expression>) -> Option<Cow<'e, str>> {
        match self.eval(expression?)? {
            Cow::Borrowed(StateValue::Text(text)) => Some(Cow::Borrowed(text.as_str())),
            Cow::Owned(StateValue::Text(text)) => Some(Cow::Owned(text)),
            _ => None,
        }
    }

    /// The words a live title, caption or label gives ([`Controls::live_text`]), cut to [`MAX_LABEL_BYTES`] where a
    /// character ends, as an item's own words keep to it: they are drawn, and go into the event of a press or of a
    /// `send`, no longer than its own could be.
    fn live_words(&self, expression: Option<&Expression>) -> Option<String> {
        let text = self.live_text(expression)?;
        Some(text[..text.floor_char_boundary(MAX_LABEL_BYTES)].to_owned())
    }

    /// What the guard `expression`, a live `shown`, `enabled` or `mark`, gives: it holds without one, and while it
    /// gives true; it gives no value, which holds as false does, when it cannot be worked out, or gives no true or
    /// false.
    fn guard(&self, expression: Option<&Expression>) -> Guard {
        let Some(expression) = expression else {
            return Guard::Holds;
        };
        match self.eval(expression).as_deref() {
            Some(StateValue::Bool(true)) => Guard::Holds,
            Some(StateValue::Bool(false)) => Guard::False,
            _ => Guard::NoValue,
        }
    }

    /// Whether what `live` belongs to, an item or a layout's node, is drawn: while its `shown` gives true, or it has
    /// none ([`Guard`]).
    fn shows(&self, live: &Live) -> Guard {
        self.guard(live.shown.as_ref())
    }

    /// Whether `item` is drawn: as a track of its `shown` gives it, or its live `shown` ([`Controls::shows`]).
    pub fn shows_item(&self, item: &HeldItem) -> Guard {
        match self.item_flag(&item.id, "shown") {
            Some(true) => Guard::Holds,
            Some(false) => Guard::False,
            None => self.shows(&item.live),
        }
    }

    /// Whether `node` is drawn: as a track of its `shown` gives it, or its live `shown` ([`Controls::shows`]).
    pub fn shows_node(&self, node: &Node) -> Guard {
        let tracks = node.id.as_ref().and_then(|id| self.tracks.nodes.get(id));
        match self.tracked(tracks, "shown") {
            Some(Sample::At(KeyValue::Bool(true))) => Guard::Holds,
            Some(Sample::At(KeyValue::Bool(false))) => Guard::False,
            _ => self.shows(&node.live),
        }
    }

    /// Whether a page drawn with these controls has a track on the `shown` of `node`, which [`Shown`]'s pass asks
    /// before it keeps an answer.
    ///
    /// [`Shown`]: crate::shown::Shown
    pub fn tracks_node(&self, node: &Node) -> bool {
        node.id
            .as_ref()
            .and_then(|id| self.tracks.nodes.get(id))
            .is_some_and(|tracks| tracks.iter().any(|track| track.property == "shown"))
    }

    /// Notes that the item `item` is not drawn, as its `shown`, or that of a node it is in, gave false or no value,
    /// as `why` says.
    pub fn hide(&mut self, item: &Id, why: Guard) {
        self.hidden.insert(item.clone());
        if why == Guard::NoValue {
            self.no_value.insert(item.clone());
        }
    }

    /// Whether `item` is drawn marked, framed for the person to see: while its live `mark` gives true when it has one,
    /// one that gives no value marking nothing, as a [`Guard`] holds; and as its own `mark` says when it has none.
    pub fn marked(&self, item: &HeldItem) -> bool {
        if let Some(mark) = self.item_flag(&item.id, "mark") {
            return mark;
        }
        match &item.live.mark {
            Some(mark) => self.guard(Some(mark)).holds(),
            None => item.mark,
        }
    }

    /// The words an item shows in place of `given`, its own title or caption, when `live` is its live property for
    /// them: the live words ([`Controls::live_words`]), none when they are empty, so that an expression can take them
    /// away; and the item's own when it has no such property, or one that gives no value.
    fn words_of(&self, live: Option<&Expression>, given: Option<&String>) -> Option<String> {
        match self.live_words(live) {
            Some(text) => (!text.is_empty()).then_some(text),
            None => given.cloned(),
        }
    }

    /// The title `item` shows: a track's words, none when they are empty, as live words are; or as
    /// [`Controls::words_of`] gives it.
    pub fn title_of(&self, item: &HeldItem) -> Option<String> {
        if let Some(words) = self.item_words(&item.id, "title") {
            return (!words.is_empty()).then_some(words);
        }
        self.words_of(item.live.title.as_ref(), item.title.as_ref())
    }

    /// The caption `item` shows, as [`Controls::title_of`] gives its title.
    pub fn caption_of(&self, item: &HeldItem) -> Option<String> {
        if let Some(words) = self.item_words(&item.id, "caption") {
            return (!words.is_empty()).then_some(words);
        }
        self.words_of(item.live.caption.as_ref(), item.caption.as_ref())
    }

    /// The text the item `item` shows in place of its content, as its `property`, `text` or `markdown`, gives it:
    /// a track's, or its live expression's ([`Controls::live_text`]); none when it has neither, or the expression
    /// gives no text.
    pub fn content_text<'e>(&'e self, item: &'e HeldItem, property: &str) -> Option<Cow<'e, str>> {
        if let Some(words) = self.item_words(&item.id, property) {
            return Some(Cow::Owned(words));
        }
        let live = match property {
            "text" => item.live.text.as_ref(),
            "markdown" => item.live.markdown.as_ref(),
            _ => None,
        };
        self.live_text(live)
    }

    /// Draws a control, the item `item`'s, with the value it shows, and takes what the person changes through it.
    /// Its label is its live `label`'s when it has one ([`Controls::live_words`]), a button's even when empty, and its
    /// own otherwise; a control whose live `enabled` is false, or gives no value, is drawn greyed, and takes nothing.
    /// A control without a live `enabled` is drawn as it always was, in no scope of its own.
    pub fn draw(&mut self, ui: &mut egui::Ui, item: &HeldItem, control: &Control) {
        let own = match control {
            Control::Button(button) => Some(&button.label),
            Control::Toggle(Toggle { label, .. })
            | Control::Choice(Choice { label, .. })
            | Control::Slider(Slider { label, .. })
            | Control::Number(Number { label, .. })
            | Control::Field(Field { label, .. })
            | Control::Transport(TransportControl { label, .. }) => label.as_ref(),
        };
        let words = self
            .item_words(&item.id, "label")
            .or_else(|| self.live_words(item.live.label.as_ref()));
        let label = match words {
            Some(text) if text.is_empty() && !matches!(control, Control::Button(_)) => None,
            Some(text) => Some(text),
            None => own.cloned(),
        };
        let label = label.as_deref();
        let draw = |controls: &mut Self, ui: &mut egui::Ui| match control {
            Control::Button(button) => controls.button(ui, item, button, label.unwrap_or_default()),
            Control::Toggle(toggle) => controls.toggle(ui, toggle, label),
            Control::Choice(choice) => controls.choice(ui, choice, label),
            Control::Slider(slider) => controls.slider(ui, slider, label),
            Control::Number(number) => controls.number(ui, number, label),
            Control::Field(field) => controls.field(ui, item, field, label),
            Control::Transport(transport) => controls.transport(ui, transport, label),
        };
        let tracked = self
            .item_flag(&item.id, "enabled")
            .map(|enabled| if enabled { Guard::Holds } else { Guard::False });
        let (rect, reached) = match (tracked, &item.live.enabled) {
            (None, None) => draw(self, ui),
            (tracked, enabled) => {
                let guard = tracked.unwrap_or_else(|| self.guard(enabled.as_ref()));
                if !guard.holds() {
                    self.disabled.insert(item.id.clone());
                    if guard == Guard::NoValue {
                        self.no_value.insert(item.id.clone());
                    }
                }
                ui.add_enabled_ui(guard.holds(), |ui| draw(self, ui)).inner
            }
        };
        self.places
            .insert(item.id.clone(), Place::of(rect, ui.clip_rect()));
        if reached {
            self.pointed.insert(item.id.clone());
        }
    }

    /// The scene `item`, drawn at `place`: its camera's numbers as the pass has them, and the person's hand on it
    /// (canvas #22). Each field that names a value of the board's state reads it, as a slider reads its `value`; a
    /// field given as a number, or left out to frame the scene, is where the camera starts, turned by the person's
    /// hand in the window alone ([`Own`]). On a page whose controls are live, and unless the scene's `orbit` is
    /// false, the view takes the person's hand ([`turn`]), and is noted where it was drawn, as a control is,
    /// so that the stand-in's `drag` and `scroll` reach it.
    pub fn scene(&mut self, ui: &mut egui::Ui, item: &HeldItem, place: egui::Rect) -> Hand {
        let HeldContent::Scene {
            camera,
            bounds,
            orbit,
            ..
        } = &item.content
        else {
            return Hand::default();
        };
        let given = camera.as_deref().cloned().unwrap_or_default();
        let id = self.salt.with(("scene", item.id.as_str()));
        let own_id = id.with("own");
        // The window's own turn of the camera, kept while the camera stays as it was put: a snapshot's page has none.
        let own = if self.live {
            ui.data(|data| data.get_temp::<Own>(own_id))
                .filter(|own| own.given == given)
                .map_or_else(CameraAt::default, |own| own.at)
        } else {
            CameraAt::default()
        };
        let at = self.camera_at(&given, &own);
        self.views
            .insert(item.id.clone(), Place::of(place, ui.clip_rect()));
        if !self.live || *orbit == Some(false) {
            return Hand {
                camera: at,
                focused: false,
            };
        }
        let response = ui
            .interact(place, id, egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        self.places
            .insert(item.id.clone(), Place::of(place, ui.clip_rect()));
        if reaches(&response) {
            self.pointed.insert(item.id.clone());
        }
        let aspect = f64::from(place.width()) / f64::from(place.height().max(1.0));
        let pose = scene::pose(&at, *bounds, aspect);
        let Some(turn) = turn(ui, &response, pose, f64::from(place.height())) else {
            return Hand {
                camera: at,
                focused: response.has_focus(),
            };
        };
        let mut own = own;
        match turn {
            Turn::Moved(moved, fields) => {
                for &field in fields {
                    let Some(number) = moved.get(field) else {
                        continue;
                    };
                    match given.value(field).and_then(CameraValue::name) {
                        Some(name) => self.set(name, StateValue::Number(number)),
                        None => own.set(field, Some(number)),
                    }
                }
            }
            Turn::Home => {
                // Back where it starts: each named value to its starting value, a person's change like any other.
                for (_, name) in given.follows() {
                    if let Some(start) = self.starts.and_then(|starts| starts.get(name)) {
                        self.set(name, start.clone());
                    }
                }
                own = CameraAt::default();
            }
        }
        ui.data_mut(|data| {
            data.insert_temp(
                own_id,
                Own {
                    given: given.clone(),
                    at: own,
                },
            );
        });
        Hand {
            camera: self.camera_at(&given, &own),
            focused: response.has_focus(),
        }
    }

    /// The numbers of the camera `given`, its names read with the values as the pass has them, and each field it does
    /// not name as `own` turned it, where it did.
    fn camera_at(&self, given: &SceneCamera, own: &CameraAt) -> CameraAt {
        let mut at = given.at(|name| self.number_of(name));
        for field in CAMERA_FIELDS {
            if given.value(field).and_then(CameraValue::name).is_none()
                && let Some(number) = own.get(field)
            {
                at.set(field, Some(number));
            }
        }
        at
    }

    /// Whether `item`, an item that is no control, takes a click on this page ([`Controls::clickable`]): on a page
    /// whose controls are live, when it has a `do`.
    pub fn takes_click(&self, item: &HeldItem) -> bool {
        self.live && !item.actions.is_empty()
    }

    /// Lets the person click `item`, an item that is no control, drawn at `rect`, when it takes a click
    /// ([`Controls::takes_click`]): a click anywhere on it runs its actions, with the item's title as the words the
    /// person saw, and, for an image whose picture is drawn as `surface` says, the pixel of the stored image that the
    /// click's press fell on, while the picture is there to click; none when the press fell beside the image, or the
    /// image is still loading or failed to load ([`pixel_at`]). For a drawing, the spot the press fell on in the
    /// drawing's units, and the id of the shape there ([`Placed::shape_at`]), while the drawing is there to click.
    /// egui gives a click to the widget pressed, wherever near it the button is let go, so the spot is the press's.
    /// It is noted where it was drawn, as a control is, so that the stand-in clicks it as the person would: an image
    /// or a drawing at its own place, an image with its size in pixels, so that a spot the stand-in names is a pixel of
    /// the image ([`Place::pixels`]).
    pub fn clickable(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        rect: egui::Rect,
        surface: Option<Surface<'_>>,
    ) {
        if !self.takes_click(item) {
            return;
        }
        let response = ui
            .interact(
                rect,
                self.salt.with(("do", item.id.as_str())),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let size = match &item.content {
            HeldContent::Image { width, height, .. } => Some([*width, *height]),
            _ => None,
        };
        self.places.insert(
            item.id.clone(),
            match &surface {
                Some(Surface::Image { place, .. }) => Place {
                    pixels: size,
                    ..Place::of(*place, ui.clip_rect())
                },
                Some(Surface::Drawing(drawn)) => Place::of(drawn.place, ui.clip_rect()),
                None => Place::of(rect, ui.clip_rect()),
            },
        );
        if reaches(&response) {
            self.pointed.insert(item.id.clone());
        }
        let pressed = self.salt.with(("do", item.id.as_str(), "pressed"));
        keep_press(ui, &response, pressed);
        if response.clicked() {
            let press = press_of_click(ui, pressed).filter(|at| ui.clip_rect().contains(*at));
            let (point, shape) = match (size, surface, press) {
                (Some(size), Some(Surface::Image { place, ready: true }), Some(at)) => {
                    (pixel_at(place, size, at).map(Point::Pixel), None)
                }
                (_, Some(Surface::Drawing(drawn)), Some(at)) if drawn.ready.is_some() => {
                    (drawn.units(at).map(Point::Units), drawn.shape_at(at))
                }
                _ => (None, None),
            };
            self.ran(item, self.title_of(item), point, shape);
        }
    }

    /// Lets the person click the links of `item`, a styled text, whose words it drew as `linked` says, over the click
    /// its `do` takes ([`Controls::clickable`]): on a page whose controls are live, and not while the person picks a
    /// spot for a note. The words of each span that names one of its links, row by row of the wrapped text, take a
    /// click there, with the pointing hand over them, and a click runs the link's actions in place of the item's `do`,
    /// with the span's words as the words the person saw, cut to [`MAX_LABEL_BYTES`] where a character ends, and the
    /// link's name ([`Trigger::Item`]). Only the rows in sight are looked at, so that a long text costs a pass what a
    /// screenful does. Each link is noted where it was drawn, at its first character in sight, so that the stand-in
    /// clicks it as the person would ([`Drawn::links`]). A span is found from the laid-out text: each row's glyphs are
    /// its characters, one each, and the runs that name a link say which characters are theirs.
    pub fn links(&mut self, ui: &mut egui::Ui, item: &HeldItem, linked: &Linked) {
        if !self.live || self.picking || item.links.is_empty() || linked.runs.is_empty() {
            return;
        }
        let clip = ui.clip_rect();
        let mut start = 0;
        for (row_index, row) in linked.galley.rows.iter().enumerate() {
            let row_start = start;
            let row_end = row_start + row.glyphs.len();
            start += row.char_count_including_newline().0;
            if row.glyphs.is_empty() || !row.rect().translate(linked.at.to_vec2()).intersects(clip)
            {
                continue;
            }
            let offset = linked.at.to_vec2() + row.pos.to_vec2();
            let first = linked
                .runs
                .partition_point(|run| run.chars.end <= row_start);
            for (run_index, run) in linked.runs.iter().enumerate().skip(first) {
                if run.chars.start >= row_end {
                    break;
                }
                let Some((name, actions)) = item
                    .links
                    .0
                    .iter()
                    .find(|(name, _)| name.as_str() == run.link)
                else {
                    continue;
                };
                let glyphs = &row.glyphs[run.chars.start.max(row_start) - row_start
                    ..run.chars.end.min(row_end) - row_start];
                let rect = glyphs.iter().fold(egui::Rect::NOTHING, |rect, glyph| {
                    rect.union(glyph.logical_rect().translate(offset))
                });
                let key = (item.id.clone(), name.clone());
                let place = Place::of(glyphs[0].logical_rect().translate(offset), clip);
                match self.links.get(&key) {
                    Some(noted) if noted.seen.is_positive() || !place.seen.is_positive() => {}
                    _ => {
                        self.links.insert(key.clone(), place);
                    }
                }
                let response = ui
                    .interact(
                        rect,
                        self.salt
                            .with(("link", item.id.as_str(), run_index, row_index)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if reaches(&response) {
                    self.pointed_links.insert(key);
                }
                if response.clicked() {
                    let words = &run.words[..run.words.floor_char_boundary(MAX_LABEL_BYTES)];
                    self.runs.push(Run {
                        trigger: Trigger::Item {
                            item: item.id.clone(),
                            label: Some(words.to_owned()),
                            point: None,
                            shape: None,
                            link: Some(name.clone()),
                        },
                        actions: actions.clone(),
                    });
                }
            }
        }
    }

    /// Lets the person pick `item`, drawn at `rect`, as the spot of a note, while the person is picking one in the
    /// window ([`Controls::picking`]): drawn over the item and all it holds, it takes the press and the drag, so that
    /// no control of the item and no `do` runs, and it shows a crosshair. A click picks the item, or, on an image drawn
    /// at `image` while its picture is there, the pixel of the stored image that the click's press fell on, as a click
    /// that runs a `do` tells it ([`pixel_at`]).
    pub fn pickable(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        rect: egui::Rect,
        image: Option<(egui::Rect, bool)>,
    ) {
        if !(self.live && self.picking) {
            return;
        }
        let response = ui
            .interact(
                rect,
                self.salt.with(("pick", item.id.as_str())),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Crosshair);
        let pressed = self.salt.with(("pick", item.id.as_str(), "pressed"));
        keep_press(ui, &response, pressed);
        if response.clicked() {
            let press = press_of_click(ui, pressed);
            let point = match (&item.content, image, press) {
                (HeldContent::Image { width, height, .. }, Some((place, true)), Some(at))
                    if ui.clip_rect().contains(at) =>
                {
                    pixel_at(place, [*width, *height], at)
                }
                _ => None,
            };
            self.picked = Some(Spot {
                item: Some(item.id.clone()),
                point,
            });
        }
    }

    /// Takes the keys the board binds that were pressed in the pass, in the order they were pressed, each with Ctrl
    /// and Shift as they were held and Alt not, when the controls are live: each runs its actions. Shift is left out
    /// for a character, which comes with Shift as the layout needs it ([`key_binding`]). The caller asks only when no
    /// widget had the keyboard as the pass began, nor the "Chimes" menu was open, so that a key typed into a field, the
    /// Enter that sends from it, a key a focused button or slider takes, or the Escape that closes the menu, runs
    /// nothing more. A key held down runs its actions once, not again as it repeats. The canvas's own keys, F5 and F6,
    /// run no binding, which a board kept from before them may hold ([`CANVAS_KEYS`]); nor does Escape in the full
    /// view, which the canvas takes to leave it.
    pub fn press_keys(&mut self, ctx: &egui::Context) {
        let Some(keys) = self.keys.filter(|keys| self.live && !keys.is_empty()) else {
            return;
        };
        let pressed: Vec<String> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !modifiers.alt => {
                        let name = format!("{key:?}");
                        let canvas = CANVAS_KEYS.contains(&name.as_str())
                            || (self.full && *key == egui::Key::Escape);
                        (!canvas).then(|| key_binding(modifiers.ctrl, modifiers.shift, &name))
                    }
                    _ => None,
                })
                .collect()
        });
        for key in pressed {
            if let Some(actions) = keys.bound(&key) {
                self.runs.push(Run {
                    trigger: Trigger::Key(key),
                    actions: actions.to_vec(),
                });
            }
        }
    }

    /// Takes the actions of `item`'s `do`, run by the person through it, who saw `label` on it, and clicked the pixel
    /// `point` of it when it is an image, or the spot `point` of it, on the shape `shape`, when it is a drawing.
    fn ran(
        &mut self,
        item: &HeldItem,
        label: Option<String>,
        point: Option<Point>,
        shape: Option<Id>,
    ) {
        if self.live && !item.actions.is_empty() {
            self.runs.push(Run {
                trigger: Trigger::Item {
                    item: item.id.clone(),
                    label,
                    point,
                    shape,
                    link: None,
                },
                actions: item.actions.clone(),
            });
        }
    }

    /// The value of `name` as the pass has it: as a control changed it earlier in the pass, or as it was.
    fn value(&self, name: &Id) -> Option<&StateValue> {
        self.changed.get(name).or_else(|| self.values.get(name))
    }

    /// The number `name` holds; none when it holds no number, which a board's checks keep any control from.
    fn number_of(&self, name: &Id) -> Option<f64> {
        match self.value(name)? {
            StateValue::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// Takes `value` as the person's change of `name`, when the controls are live and it changes something.
    fn set(&mut self, name: &Id, value: StateValue) {
        if self.live && self.value(name) != Some(&value) {
            self.changed.insert(name.clone(), value);
        }
    }

    /// A button, the item `item`'s, that shows `label`: each press adds 1 to the number it counts, when it counts one,
    /// and is a press for the session's events, which carries the label; or, when the item has a `do`, runs its
    /// actions in place of the press.
    fn button(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        button: &Button,
        label: &str,
    ) -> (egui::Rect, bool) {
        let count = button
            .value
            .as_ref()
            .map(|value| (value, self.number_of(value)));
        let response = ui.add_enabled(
            count.is_none_or(|(_, count)| count.is_some()),
            egui::Button::new(cut(label, SHOWN_LABEL_CHARS)),
        );
        if response.clicked() {
            if let Some((value, Some(count))) = count {
                self.set(value, StateValue::Number(count + 1.0));
            }
            if !item.actions.is_empty() {
                self.ran(item, Some(label.to_owned()), None, None);
            } else if self.live {
                self.pressed.push(Press {
                    item: item.id.clone(),
                    label: label.to_owned(),
                });
            }
        }
        (response.rect, reaches(&response))
    }

    /// A transport (canvas #49): `label` above, then one button that plays its clock, "Play", or pauses it, "Pause",
    /// with the clock's position beside it to one decimal of a beat; and below them, over its `range`, or over the
    /// clock's loop without one, a slider that shows the position within it and seeks the clock to the beat a move
    /// sets. Without either there is no slider. A clock the board does not have is drawn greyed, and takes nothing.
    fn transport(
        &mut self,
        ui: &mut egui::Ui,
        transport: &TransportControl,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        let shown = self.clocks.get(&transport.clock).copied();
        let range = transport
            .range
            .map(|[from, to]| (from, to))
            .or_else(|| shown.and_then(|shown| shown.looped));
        let inner = ui.vertical(|ui| {
            if let Some(label) = label {
                ui.label(cut(label, SHOWN_LABEL_CHARS));
            }
            let (pressed, button_reaches) = ui
                .horizontal(|ui| {
                    let playing = shown.is_some_and(|shown| shown.now.playing);
                    let response = ui.add_enabled(
                        shown.is_some(),
                        egui::Button::new(if playing { "Pause" } else { "Play" }),
                    );
                    if let Some(shown) = shown {
                        ui.label(format!("{:.1}", shown.now.position));
                    }
                    (response.clicked(), reaches(&response))
                })
                .inner;
            let (sought, slider_reaches) = match range {
                Some((from, to)) if from < to => {
                    let mut value = shown.map_or(from, |shown| shown.now.position.clamp(from, to));
                    ui.spacing_mut().slider_width =
                        (ui.available_width() - VALUE_ROOM).clamp(SLIDER_WIDTH.0, SLIDER_WIDTH.1);
                    let response = ui.add_enabled(
                        shown.is_some(),
                        egui::Slider::new(&mut value, from..=to).show_value(false),
                    );
                    (response.changed().then_some(value), reaches(&response))
                }
                _ => (None, false),
            };
            (pressed, sought, button_reaches || slider_reaches)
        });
        let (pressed, sought, reached) = inner.inner;
        if self.live {
            if pressed {
                self.moved
                    .push((transport.clock.clone(), ClockMove::Toggle));
            }
            if let Some(beats) = sought {
                self.moved
                    .push((transport.clock.clone(), ClockMove::Seek(beats)));
            }
        }
        (inner.response.rect, reached)
    }

    /// A toggle: a checkbox, ticked while its value is true, with `label` beside it; a click flips the value.
    fn toggle(
        &mut self,
        ui: &mut egui::Ui,
        toggle: &Toggle,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        let held = match self.value(&toggle.value) {
            Some(StateValue::Bool(on)) => Some(*on),
            _ => None,
        };
        let mut on = held.unwrap_or(false);
        let checkbox = match label {
            Some(label) => egui::Checkbox::new(&mut on, cut(label, SHOWN_LABEL_CHARS)),
            None => egui::Checkbox::without_text(&mut on),
        };
        let response = ui.add_enabled(held.is_some(), checkbox);
        if response.changed() {
            self.set(&toggle.value, StateValue::Bool(on));
        }
        (response.rect, reaches(&response))
    }

    /// A choice: its options side by side as buttons, or one per line as radio buttons, the one equal to its value
    /// selected, under `label`; a click on an option sets the value to the option's.
    fn choice(
        &mut self,
        ui: &mut egui::Ui,
        choice: &Choice,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        if let Some(label) = label {
            ui.label(cut(label, SHOWN_LABEL_CHARS));
        }
        let held = self
            .value(&choice.value)
            .filter(|value| value.type_of() == choice.needs())
            .cloned();
        let list = choice.style == Some(ChoiceStyle::List);
        let (picked, rect, reached) = ui
            .add_enabled_ui(held.is_some(), |ui| {
                let options = |ui: &mut egui::Ui| {
                    let mut picked = None;
                    let mut rect = egui::Rect::NOTHING;
                    let mut reached = false;
                    for option in &choice.options {
                        let words = match &option.label {
                            Some(label) => cut(label, SHOWN_LABEL_CHARS).into_owned(),
                            None => cut(&shown(&option.value), SHOWN_LABEL_CHARS).into_owned(),
                        };
                        let selected = held.as_ref() == Some(&option.value);
                        let response = if list {
                            ui.radio(selected, words)
                        } else {
                            ui.selectable_label(selected, words)
                        };
                        rect = rect.union(response.rect);
                        reached |= reaches(&response);
                        if response.clicked() {
                            picked = Some(option.value.clone());
                        }
                    }
                    (picked, rect, reached)
                };
                if list {
                    options(ui)
                } else {
                    ui.horizontal_wrapped(options).inner
                }
            })
            .inner;
        if let Some(picked) = picked {
            self.set(&choice.value, picked);
        }
        (rect, reached)
    }

    /// A slider from `min` to `max`, with its value beside it as it stands. The track shows the value within the
    /// range and on the step, without changing it; a move sets a value there. `label` is above it.
    fn slider(
        &mut self,
        ui: &mut egui::Ui,
        slider: &Slider,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        if let Some(label) = label {
            ui.label(cut(label, SHOWN_LABEL_CHARS));
        }
        let held = self.number_of(&slider.value);
        let range = Range {
            min: Some(slider.min),
            max: Some(slider.max),
            step: slider.step,
        };
        let (moved, rect, reached) = ui
            .horizontal(|ui| {
                // As egui keeps a value within the range and on the step itself, before the person moves it, the
                // value given it is one already: so only a move changes it.
                let mut value = range.keep(held.unwrap_or(slider.min));
                ui.spacing_mut().slider_width =
                    (ui.available_width() - VALUE_ROOM).clamp(SLIDER_WIDTH.0, SLIDER_WIDTH.1);
                let mut track =
                    egui::Slider::new(&mut value, slider.min..=slider.max).show_value(false);
                if let Some(step) = slider.step {
                    track = track.step_by(step).max_decimals(range.decimals());
                }
                let response = ui.add_enabled(held.is_some(), track);
                if let Some(held) = held {
                    ui.label(shown(&StateValue::Number(held)));
                }
                (
                    response.changed().then_some(value),
                    response.rect,
                    reaches(&response),
                )
            })
            .inner;
        if let Some(value) = moved {
            self.set(&slider.value, StateValue::Number(range.keep(value)));
        }
        (rect, reached)
    }

    /// A number: its value in a box the person drags left or right, or clicks to type into, within its range and on
    /// its step; the step is also how much a drag of one point changes it, 1 without one. A number typed counts once
    /// Enter is pressed or the box is left: egui would otherwise take each keystroke's number, as "1" on the way to
    /// "15", which the range and the step then change, and egui drops the text typed once its value is changed.
    /// `label` is beside it.
    fn number(
        &mut self,
        ui: &mut egui::Ui,
        number: &Number,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        let held = self.number_of(&number.value);
        let range = Range {
            min: number.min,
            max: number.max,
            step: number.step,
        };
        let (moved, rect, reached) = ui
            .horizontal(|ui| {
                if let Some(label) = label {
                    ui.label(cut(label, SHOWN_LABEL_CHARS));
                }
                // Within the range already, as egui would otherwise bring it there and take that for a change.
                let mut value = range.clamp(held.unwrap_or(0.0));
                let drag = egui::DragValue::new(&mut value)
                    .speed(number.step.unwrap_or(1.0))
                    .update_while_editing(false)
                    .range(
                        number.min.unwrap_or(f64::NEG_INFINITY)
                            ..=number.max.unwrap_or(f64::INFINITY),
                    );
                let response = ui.add_enabled(held.is_some(), drag);
                (
                    response.changed().then_some(value),
                    response.rect,
                    reaches(&response),
                )
            })
            .inner;
        if let Some(value) = moved {
            self.set(&number.value, StateValue::Number(range.keep(value)));
        }
        (rect, reached)
    }

    /// A field: a box the person types text into, of one line or several, whose value follows the text as it is
    /// typed. The board takes no text past the caps of its state, and the box shows what the board took. A field
    /// whose item has a `do` runs its actions as the person presses the key that sends: Enter in a field of one line,
    /// which egui takes as the end of the input, and Ctrl+Enter in one of several, where Enter starts a new line.
    /// `label` is above it, and the event a `send` records carries it.
    fn field(
        &mut self,
        ui: &mut egui::Ui,
        item: &HeldItem,
        field: &Field,
        label: Option<&str>,
    ) -> (egui::Rect, bool) {
        if let Some(label) = label {
            ui.label(cut(label, SHOWN_LABEL_CHARS));
        }
        let held = match self.value(&field.value) {
            Some(StateValue::Text(text)) => Some(text.clone()),
            _ => None,
        };
        let enabled = held.is_some();
        let mut text = held.unwrap_or_default();
        let lines = field.lines.unwrap_or(1).max(1);
        let mut edit = if lines > 1 {
            egui::TextEdit::multiline(&mut text).desired_rows(lines as usize)
        } else {
            egui::TextEdit::singleline(&mut text)
        }
        .id(self.salt.with(("field", item.id.as_str())))
        .desired_width(f32::INFINITY);
        if let Some(placeholder) = &field.placeholder {
            edit = edit.hint_text(cut(placeholder, SHOWN_LABEL_CHARS).into_owned());
        }
        let response = ui.add_enabled(enabled, edit);
        if response.changed() {
            self.set(&field.value, StateValue::Text(text));
        }
        // Enter as it is pressed, not as it repeats while held, as the board's keys are read: so a held Ctrl+Enter
        // sends once.
        let enter = ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if lines == 1 || modifiers.ctrl
                )
            })
        });
        let sent = enter
            && if lines > 1 {
                response.has_focus()
            } else {
                response.lost_focus()
            };
        if sent {
            self.ran(item, label.map(str::to_owned), None, None);
        }
        (response.rect, reaches(&response))
    }
}

/// Where the press fell of the click a pass's input gives, which egui hands the widget pressed ([`click_press`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum ClickPress {
    /// In the pass, before the release that ends it, at this spot.
    InPass(egui::Pos2),
    /// In an earlier pass, where the widget kept it.
    Before,
    /// Nowhere: the pass lets go of no primary button, as for a click by the keyboard.
    None,
}

/// Keeps where the press that is down on the widget that answered `response` fell, under `kept`, from the pass of the
/// press to the pass of the release ([`press_of_click`]).
fn keep_press(ui: &egui::Ui, response: &egui::Response, kept: egui::Id) {
    if response.is_pointer_button_down_on()
        && let Some(origin) = ui.input(|input| input.pointer.press_origin())
    {
        ui.data_mut(|data| data.insert_temp(kept, origin));
    }
}

/// Where the press fell of the click a widget took in the pass: in the pass, or in an earlier one, as
/// [`keep_press`] kept it under `kept`; none for a click by the keyboard.
fn press_of_click(ui: &egui::Ui, kept: egui::Id) -> Option<egui::Pos2> {
    match ui.input(click_press) {
        ClickPress::InPass(at) => Some(at),
        ClickPress::Before => ui.data_mut(|data| data.remove_temp::<egui::Pos2>(kept)),
        ClickPress::None => None,
    }
}

/// Where the press fell of the click that `input`, a pass's, ends: the last press of the primary button before its
/// last release in the pass, or an earlier pass's when the pass has no press before that release; none when it lets
/// go of no primary button.
fn click_press(input: &egui::InputState) -> ClickPress {
    let mut press = None;
    let mut click = ClickPress::None;
    for event in &input.events {
        if let egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            ..
        } = event
        {
            if *pressed {
                press = Some(*pos);
            } else {
                click = press.take().map_or(ClickPress::Before, ClickPress::InPass);
            }
        }
    }
    click
}

/// The pixel of an image of `size` pixels, drawn scaled to fill `place`, that the spot `at` falls on: `[x, y]` from
/// its top left, each a whole number from 0 to its width or height less 1, the right and bottom edges of the place
/// counting as the last pixel. None for a spot beside the image, and for an image or a place of no size.
pub fn pixel_at(place: egui::Rect, size: [u32; 2], at: egui::Pos2) -> Option<[u32; 2]> {
    if !place.contains(at) || !place.is_positive() || size.contains(&0) {
        return None;
    }
    let along = |offset: f32, span: f32, pixels: u32| {
        let pixel = (f64::from(offset) / f64::from(span) * f64::from(pixels)).floor();
        // The offset is within the span, so the pixel is from 0 to `pixels`, which only the far edge reaches.
        (pixel.max(0.0) as u32).min(pixels - 1)
    };
    Some([
        along(at.x - place.min.x, place.width(), size[0]),
        along(at.y - place.min.y, place.height(), size[1]),
    ])
}

/// How many degrees a drag across a 3D view's whole height turns its camera, about y or up and down; across its width,
/// as many for each height's worth.
const ORBIT_DEGREES: f64 = 180.0;

/// How many points of the wheel bring a 3D view's camera e times nearer its target, as egui's Ctrl and wheel zoom.
const ZOOM_POINTS: f64 = 200.0;

/// How many degrees a press of an arrow key turns a 3D view's camera.
const KEY_DEGREES: f64 = 10.0;

/// How far a press of Shift and an arrow key pans a 3D view's camera, in shares of the view's height.
const KEY_PAN: f64 = 0.1;

/// How many times nearer a press of + brings a 3D view's camera, and - takes it farther.
const KEY_ZOOM: f64 = 1.25;

/// What the person's hand gave a 3D view in a pass ([`Controls::scene`]): its camera's numbers, and whether the view
/// has the keyboard, which the page shows with a ring.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Hand {
    /// The camera's numbers as the pass leaves them.
    pub camera: CameraAt,
    /// Whether the view has the keyboard, reached with Tab.
    pub focused: bool,
}

/// The window's own turn of a 3D view's camera, of the fields the camera gives as numbers or leaves out: kept in the
/// egui context while the camera stays as it was put, `given`, never on disk and never read back.
#[derive(Debug, Clone, PartialEq)]
struct Own {
    given: SceneCamera,
    at: CameraAt,
}

/// What the person's hand did to a 3D view's camera in a pass.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Turn {
    /// Moved it to the pose, which changed the fields listed.
    Moved(CameraAt, &'static [CameraField]),
    /// Brought it back to where it starts: a double-click, or Home.
    Home,
}

/// The fields an orbit changes.
const ORBITED: [CameraField; 2] = [CameraField::Yaw, CameraField::Pitch];

/// The fields a pan changes.
const PANNED: [CameraField; 3] = [
    CameraField::Target(0),
    CameraField::Target(1),
    CameraField::Target(2),
];

/// The field a zoom changes.
const ZOOMED: [CameraField; 1] = [CameraField::Distance];

/// What the person's hand does in the pass to a 3D view, which answered `response`, its camera at `pose`, the view
/// `height` points high; none when it does nothing. A primary drag orbits it, the scene following the hand; a
/// secondary drag, or a primary one with Shift, pans it, what is under the pointer staying under it; Ctrl and the
/// wheel, or a pinch, zoom it, and the plain wheel once the person pressed on the view, until the pointer leaves it,
/// the wheel taken from the board's scrolling then. With the keyboard, reached with Tab, the arrows turn it as a drag
/// that way does, Shift and the arrows pan it, + and - zoom it; and Home, or a double-click, brings it back.
fn turn(ui: &egui::Ui, response: &egui::Response, pose: Pose, height: f64) -> Option<Turn> {
    let degrees = ORBIT_DEGREES / height.max(1.0);
    let metres = pose.metres_per_point(height);
    let orbit = |pose: Pose, [dx, dy]: [f64; 2]| pose.orbited(-dx * degrees, dy * degrees);
    let pan = |pose: Pose, [dx, dy]: [f64; 2]| pose.panned(-dx * metres, dy * metres);
    let moved = |pose: Pose, fields| Some(Turn::Moved(camera_of(pose), fields));
    // First, as a press that goes on into a drag counts too.
    let wheel = remember_wheel(ui, response);
    if response.double_clicked() {
        return Some(Turn::Home);
    }
    let shift = ui.input(|input| input.modifiers.shift);
    if response.dragged() {
        let delta = response.drag_delta();
        let delta = [f64::from(delta.x), f64::from(delta.y)];
        if delta != [0.0, 0.0] {
            if response.dragged_by(egui::PointerButton::Secondary)
                || (shift && response.dragged_by(egui::PointerButton::Primary))
            {
                return moved(pan(pose, delta), &PANNED);
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                return moved(orbit(pose, delta), &ORBITED);
            }
        }
    }
    if response.contains_pointer() {
        let zoom = f64::from(ui.input(|input| input.zoom_delta()));
        if zoom != 1.0 {
            return moved(pose.zoomed(zoom), &ZOOMED);
        }
        if wheel {
            // Shift turns the wheel sideways, which zooms as well.
            let scrolled =
                ui.input(|input| input.smooth_scroll_delta.x + input.smooth_scroll_delta.y);
            if scrolled != 0.0 {
                // The wheel is the view's now: the board does not scroll with it.
                ui.ctx()
                    .input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
                return moved(
                    pose.zoomed((f64::from(scrolled) / ZOOM_POINTS).exp()),
                    &ZOOMED,
                );
            }
        }
    }
    if !response.has_focus() {
        return None;
    }
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            response.id,
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        );
    });
    let presses = |key| ui.input(|input| input.num_presses(key)) as f64;
    if presses(egui::Key::Home) > 0.0 {
        return Some(Turn::Home);
    }
    let right = presses(egui::Key::ArrowRight) - presses(egui::Key::ArrowLeft);
    let down = presses(egui::Key::ArrowDown) - presses(egui::Key::ArrowUp);
    if right != 0.0 || down != 0.0 {
        return if shift {
            let step = KEY_PAN * height;
            moved(pan(pose, [right * step, down * step]), &PANNED)
        } else {
            let step = KEY_DEGREES / degrees;
            moved(orbit(pose, [right * step, down * step]), &ORBITED)
        };
    }
    let nearer = presses(egui::Key::Plus) + presses(egui::Key::Equals) - presses(egui::Key::Minus);
    if nearer != 0.0 {
        return moved(pose.zoomed(KEY_ZOOM.powf(nearer)), &ZOOMED);
    }
    None
}

/// Whether the plain wheel zooms the 3D view that answered `response` in this pass: from a press on it until the
/// pointer leaves it, kept in the egui context from pass to pass.
fn remember_wheel(ui: &egui::Ui, response: &egui::Response) -> bool {
    let kept = response.id.with("wheel");
    let mut zooms = ui.data(|data| data.get_temp::<bool>(kept)).unwrap_or(false);
    if response.is_pointer_button_down_on() {
        zooms = true;
    }
    if !response.contains_pointer() {
        zooms = false;
    }
    ui.data_mut(|data| data.insert_temp(kept, zooms));
    zooms
}

/// A pose's numbers, every field given.
fn camera_of(pose: Pose) -> CameraAt {
    CameraAt {
        yaw: Some(pose.yaw),
        pitch: Some(pose.pitch),
        distance: Some(pose.distance),
        target: pose.target.map(Some),
        fov: Some(pose.fov),
    }
}

/// A sound's length as its item shows it, `m:ss.s`: `0:00.5`, `1:15.3`.
pub fn length(secs: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let tenths = (secs.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths % 600 / 10, tenths % 10)
}

/// Whether a press at the pointer, as it is in this pass, would reach the widget that answered `response`: egui hovers
/// only the widget on top that a press there would reach, so one under another widget drawn over it is not hovered
/// ([`egui::Response::hovered`]). egui's `contains_pointer` would not do: it holds for every widget under the pointer
/// in the same layer, the one drawn over the other among them. A disabled widget, which no press reaches and egui
/// never hovers, counts as reached when the pointer is over it, and nothing of another layer covers it.
fn reaches(response: &egui::Response) -> bool {
    if response.enabled() {
        response.hovered()
    } else {
        response.contains_pointer()
    }
}

/// The range a slider or a number keeps to: its ends, each finite where it has one, and the step its values keep to,
/// counted from `min`, or from 0 without one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Range {
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
}

impl Range {
    /// `value` brought within the ends.
    fn clamp(self, value: f64) -> f64 {
        let value = self.min.map_or(value, |min| value.max(min));
        self.max.map_or(value, |max| value.min(max))
    }

    /// The decimals a value on the step keeps: as many as the step and the value it counts from are written with,
    /// so that a step of 0.1 gives 0.3 and not 0.30000000000000004.
    fn decimals(self) -> usize {
        decimals(self.step.unwrap_or(1.0)).max(decimals(self.min.unwrap_or(0.0)))
    }

    /// `value` within the ends and on the step: the step nearest to it, or the last within the ends where that is
    /// past them, which a range whose length is no whole number of steps has. A value with no step is only brought
    /// within the ends.
    fn keep(self, value: f64) -> f64 {
        let value = self.clamp(value);
        let Some(step) = self.step.filter(|step| step.is_finite() && *step > 0.0) else {
            return value;
        };
        let from = self.min.unwrap_or(0.0);
        let mut steps = ((value - from) / step).round();
        if let Some(max) = self.max {
            steps = steps.min(self.last_step(from, step, max));
        }
        if self.min.is_none() {
            // Counted from 0, a step may fall below no end; one within the range is all that is asked.
            return egui::emath::round_to_decimals(from + steps * step, self.decimals());
        }
        let on_step = egui::emath::round_to_decimals(from + steps.max(0.0) * step, self.decimals());
        self.clamp(on_step)
    }

    /// How many steps of `step` from `from` the last one within `max` is: the whole number nearest to the range's
    /// length in steps, or one fewer where that one ends past `max`. The nearest and not the whole number below, as
    /// floats put a length of whole steps a hair under it: 0.3 is 2.9999999999999996 steps of 0.1.
    fn last_step(self, from: f64, step: f64, max: f64) -> f64 {
        let last = ((max - from) / step).round();
        if egui::emath::round_to_decimals(from + last * step, self.decimals()) > max {
            last - 1.0
        } else {
            last
        }
    }
}

/// How many decimals `value` is written with, as Rust writes a float at its shortest, at most [`MOST_DECIMALS`].
fn decimals(value: f64) -> usize {
    value
        .to_string()
        .split_once('.')
        .map_or(0, |(_, after)| after.len())
        .min(MOST_DECIMALS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spot_on_an_image_is_the_pixel_of_the_stored_image_under_it_and_one_beside_it_is_none() {
        // 3,000 by 2,000 pixels drawn at 750 by 500 points, from (10, 20): four pixels a point.
        let place = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(750.0, 500.0));
        let size = [3000, 2000];
        let at = |x: f32, y: f32| pixel_at(place, size, egui::pos2(x, y));

        assert_eq!(at(10.0, 20.0), Some([0, 0]), "the top left corner");
        assert_eq!(at(10.2, 20.2), Some([0, 0]));
        assert_eq!(at(10.25, 20.5), Some([1, 2]));
        assert_eq!(at(385.0, 270.0), Some([1500, 1000]));
        assert_eq!(
            at(760.0, 520.0),
            Some([2999, 1999]),
            "the far edges are the last pixel"
        );
        for beside in [(9.9, 30.0), (30.0, 19.9), (760.1, 30.0), (30.0, 520.1)] {
            assert_eq!(at(beside.0, beside.1), None, "{beside:?}");
        }
        // Drawn at its size, a point a pixel.
        let own = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));
        assert_eq!(
            pixel_at(own, [200, 100], egui::pos2(37.5, 81.5)),
            Some([37, 81])
        );
        assert_eq!(
            pixel_at(own, [0, 100], egui::pos2(1.0, 1.0)),
            None,
            "an image of no size"
        );
        let flat = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 0.0));
        assert_eq!(
            pixel_at(flat, [200, 100], egui::pos2(1.0, 0.0)),
            None,
            "a place of no size"
        );
    }

    #[test]
    fn each_operator_is_worked_out_with_the_values_of_the_pass_as_a_control_changed_them() {
        let values: State = serde_json::from_value(serde_json::json!({
            "count": 7, "half": 2.5, "on": true, "name": "Ada", "empty": ""
        }))
        .unwrap();
        let mut controls = Controls::live(&values, egui::Id::new("operators"));
        let eval = |controls: &Controls<'_>, expression: serde_json::Value| {
            let expression: Expression = serde_json::from_value(expression).unwrap();
            controls.eval(&expression).map(Cow::into_owned)
        };
        let value =
            |json: serde_json::Value| Some(serde_json::from_value::<StateValue>(json).unwrap());
        let v = |name: &str| serde_json::json!({"value": name});
        for (expression, gives) in [
            (v("count"), serde_json::json!(7)),
            (
                serde_json::json!({"eq": [v("name"), "Ada"]}),
                serde_json::json!(true),
            ),
            (
                serde_json::json!({"ne": [v("on"), true]}),
                serde_json::json!(false),
            ),
            (
                serde_json::json!({"lt": [v("half"), v("count")]}),
                serde_json::json!(true),
            ),
            (
                serde_json::json!({"le": [v("count"), 7]}),
                serde_json::json!(true),
            ),
            (
                serde_json::json!({"gt": [v("count"), 7]}),
                serde_json::json!(false),
            ),
            (
                serde_json::json!({"ge": [v("half"), 3]}),
                serde_json::json!(false),
            ),
            (
                serde_json::json!({"and": [v("on"), true, {"ne": [v("empty"), ""]}]}),
                serde_json::json!(false),
            ),
            (
                serde_json::json!({"or": [false, v("on")]}),
                serde_json::json!(true),
            ),
            (
                serde_json::json!({"not": v("on")}),
                serde_json::json!(false),
            ),
            (
                serde_json::json!({"add": [v("count"), v("half"), 1]}),
                serde_json::json!(10.5),
            ),
            (
                serde_json::json!({"sub": [v("count"), 10]}),
                serde_json::json!(-3),
            ),
            (
                serde_json::json!({"mul": [v("count"), v("half")]}),
                serde_json::json!(17.5),
            ),
            (
                serde_json::json!({"div": [v("count"), 2]}),
                serde_json::json!(3.5),
            ),
            (
                serde_json::json!({"div": [v("count"), 0]}),
                serde_json::json!(0),
            ),
            (
                serde_json::json!({"mod": [v("count"), 3]}),
                serde_json::json!(1),
            ),
            (serde_json::json!({"mod": [-1, 3]}), serde_json::json!(2)),
            (
                serde_json::json!({"mod": [v("count"), 0]}),
                serde_json::json!(0),
            ),
            (
                serde_json::json!({"choose": [v("on"), "yes", "no"]}),
                serde_json::json!("yes"),
            ),
            (
                serde_json::json!({"format": ["{} has {} ({}) {{{}}}", v("name"), v("count"), v("half"), v("on")]}),
                serde_json::json!("Ada has 7 (2.5) {true}"),
            ),
        ] {
            assert_eq!(
                eval(&controls, expression.clone()),
                value(gives),
                "{expression}"
            );
        }
        // A value a control changed earlier in the pass is what the expressions read from then on.
        controls.set(&Id::new("count").unwrap(), StateValue::Number(8.0));
        assert_eq!(
            eval(
                &controls,
                serde_json::json!({"format": ["{} so far", v("count")]})
            ),
            value(serde_json::json!("8 so far"))
        );
    }

    #[test]
    fn the_key_names_a_board_binds_are_egui_s_keys_as_its_code_names_them() {
        let names: Vec<String> = egui::Key::ALL
            .iter()
            .map(|key| format!("{key:?}"))
            .collect();
        assert_eq!(
            names,
            symbios_canvas_protocol::action::KEY_NAMES,
            "the protocol's key names follow the egui this build has"
        );
    }

    fn range(min: Option<f64>, max: Option<f64>, step: Option<f64>) -> Range {
        Range { min, max, step }
    }

    #[test]
    fn a_value_is_kept_within_its_range_on_its_step_counted_from_min() {
        let slider = range(Some(40.0), Some(200.0), Some(5.0));
        assert_eq!(slider.keep(47.3), 45.0);
        assert_eq!(slider.keep(48.0), 50.0);
        assert_eq!(slider.keep(-10.0), 40.0);
        assert_eq!(slider.keep(1e9), 200.0);
        // A range of no whole number of steps keeps to the last step within it.
        let uneven = range(Some(0.0), Some(10.0), Some(4.0));
        assert_eq!(uneven.keep(10.0), 8.0);
        assert_eq!(uneven.keep(9.9), 8.0);
        // Counted from `min`, not from 0.
        assert_eq!(range(Some(1.0), Some(9.0), Some(2.0)).keep(4.2), 5.0);
        // A step of a tenth gives tenths.
        let tenths = range(Some(0.0), Some(1.0), Some(0.1));
        assert_eq!(tenths.keep(0.29), 0.3);
        assert_eq!(tenths.keep(0.7000000001), 0.7);
        assert_eq!(tenths.decimals(), 1);
        // A range of whole steps that floats put a hair under them still reaches its end: 0.3 is
        // 2.9999999999999996 steps of 0.1, and 0.7 - 0.1 as many of 0.2.
        let short = range(Some(0.0), Some(0.3), Some(0.1));
        assert_eq!(short.keep(0.3), 0.3);
        assert_eq!(short.keep(5.0), 0.3);
        assert_eq!(range(Some(0.1), Some(0.7), Some(0.2)).keep(0.7), 0.7);
        assert_eq!(range(None, Some(0.7), Some(0.1)).keep(0.7), 0.7);
        // A number without a `min` counts its steps from 0, and one without a step is only kept within its ends.
        assert_eq!(range(None, Some(10.0), Some(0.5)).keep(-3.3), -3.5);
        assert_eq!(range(None, None, None).keep(-3.3), -3.3);
        assert_eq!(range(Some(0.0), None, None).keep(-3.3), 0.0);
        assert_eq!(decimals(0.25), 2);
        assert_eq!(decimals(40.0), 0);
        assert_eq!(decimals(1e-30), MOST_DECIMALS);
    }

    #[test]
    fn a_value_kept_within_its_range_is_one_egui_keeps_as_it_is() {
        // egui brings a slider's value within its range and onto its step before the person moves it, and a value
        // it changed so would be taken for the person's change: the value given it is one it leaves as it is.
        for (min, max, step, value) in [
            (40.0, 200.0, Some(5.0), 47.3),
            (0.0, 1.0, Some(0.1), 0.3),
            (0.0, 10.0, Some(4.0), 10.0),
            (-1.0, 1.0, None, 0.123_456_789),
            (0.0, 100.0, Some(25.0), 160.0),
            (0.0, 0.3, Some(0.1), 0.3),
            (0.1, 0.7, Some(0.2), 0.7),
            (0.0, 0.35, Some(0.05), 0.35),
        ] {
            let kept = range(Some(min), Some(max), step);
            let mut shown = kept.keep(value);
            let ctx = egui::Context::default();
            let mut changed = false;
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut track = egui::Slider::new(&mut shown, min..=max).show_value(false);
                if let Some(step) = step {
                    track = track.step_by(step).max_decimals(kept.decimals());
                }
                changed = ui.add(track).changed();
            });
            output.drop_without_applying_deltas();
            assert!(
                !changed,
                "{value} on {min}..={max} by {step:?} shown as {shown}"
            );
        }
    }

    /// A clock of the board standing at `position`, paused.
    fn standing(position: f64) -> BTreeMap<Id, ClockShown> {
        BTreeMap::from([(
            Id::new("song").unwrap(),
            ClockShown {
                now: ClockNow {
                    playing: false,
                    position,
                    tempo: Some(60.0),
                },
                looped: None,
            },
        )])
    }

    #[test]
    fn a_tracks_value_takes_the_place_of_the_property_it_moves_at_its_clocks_position() {
        let item: HeldItem = serde_json::from_value(serde_json::json!({
            "id": "note", "title": "Own", "live": {"caption": "words"},
            "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 1}
        }))
        .unwrap();
        let node: Node = serde_json::from_value(serde_json::json!({
            "id": "deck", "pages": [{"item": "a"}, {"item": "b"}, {"item": "c"}], "page": "p"
        }))
        .unwrap();
        let tracks: Vec<Track> = serde_json::from_value(serde_json::json!([
            {"clock": "song", "item": "note", "property": "title", "keys": [[0, "One"], [2, "Two"], [2, ""]]},
            {"clock": "song", "item": "note", "property": "shown", "keys": [[1, true], [3, false]]},
            {"clock": "song", "item": "note", "property": "mark", "keys": [[0, false], [3, true]]},
            {"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [4, 2]]},
            {"clock": "elsewhere", "item": "note", "property": "caption", "keys": [[0, "never"]]}
        ]))
        .unwrap();
        let values = State::from([(Id::new("p").unwrap(), StateValue::Number(2.0))]);
        let at = |position: f64| {
            let controls = Controls::still(&values)
                .with_clocks(standing(position))
                .with_tracks(&tracks);
            (
                controls.title_of(&item),
                controls.shows_item(&item),
                controls.marked(&item),
                controls.page_number(&node, &Id::new("p").unwrap()),
            )
        };

        // Before the first key, its value; a jump at beat 2 takes the later key; an empty title takes it away.
        assert_eq!(
            at(0.0),
            (Some("One".into()), Guard::Holds, false, Some(0.0))
        );
        assert_eq!(
            at(1.0),
            (Some("One".into()), Guard::Holds, false, Some(0.5))
        );
        assert_eq!(at(2.0), (None, Guard::Holds, false, Some(1.0)));
        assert_eq!(at(3.5), (None, Guard::False, true, Some(1.75)));
        assert_eq!(at(9.0), (None, Guard::False, true, Some(2.0)));
        // A track on a clock the pass lacks gives nothing: the live caption's expression stands.
        let controls = Controls::still(&values)
            .with_clocks(standing(0.0))
            .with_tracks(&tracks);
        assert_eq!(controls.caption_of(&item).as_deref(), Some("words"));
        // Without tracks, the node's page is its value's.
        let bare = Controls::still(&values).with_clocks(standing(0.0));
        assert_eq!(bare.page_number(&node, &Id::new("p").unwrap()), Some(2.0));
        assert_eq!(bare.title_of(&item), Some("Own".into()));
    }

    /// A scene item `item` of one box of a metre, whose camera is `camera`, its `orbit` as `orbit` says.
    fn view(item: &str, camera: serde_json::Value, orbit: Option<bool>) -> HeldItem {
        let mut content = serde_json::json!({
            "kind": "scene", "nodes": [{"box": [1, 1, 1]}], "camera": camera,
            "models": {}, "bounds": [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]
        });
        if let Some(orbit) = orbit {
            content["orbit"] = serde_json::json!(orbit);
        }
        serde_json::from_value(serde_json::json!({"id": item, "content": content})).unwrap()
    }

    /// 3D views side by side, each 320 by 200 points, atop a page that scrolls, drawn pass after pass in an egui
    /// context of their own as the window draws a board: the values take what each pass changed.
    struct Bench {
        ctx: egui::Context,
        time: f64,
        items: Vec<HeldItem>,
        values: State,
        starts: State,
        /// Where each view was drawn in the last pass.
        rects: Vec<egui::Rect>,
        /// How far the page was scrolled in the last pass.
        scrolled: f32,
    }

    impl Bench {
        fn new(items: Vec<HeldItem>, state: serde_json::Value) -> Self {
            let starts: State = serde_json::from_value(state).unwrap();
            let mut bench = Self {
                ctx: egui::Context::default(),
                time: 0.0,
                items,
                values: starts.clone(),
                starts,
                rects: Vec::new(),
                scrolled: 0.0,
            };
            bench.pass(Vec::new());
            bench.pass(Vec::new());
            bench
        }

        /// One pass with `events`: what each view's hand gave in it.
        fn pass(&mut self, events: Vec<egui::Event>) -> Vec<Hand> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 400.0),
                )),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            self.time += 1.0 / 60.0;
            let (values, starts, items) = (&self.values, &self.starts, &self.items);
            let (mut hands, mut rects, mut scrolled, mut changed) =
                (Vec::new(), Vec::new(), 0.0, State::new());
            self.ctx
                .run_ui(input, |ui| {
                    let mut controls =
                        Controls::live(values, egui::Id::new("bench")).with_starts(starts);
                    egui::CentralPanel::default().show(ui, |ui| {
                        scrolled = egui::ScrollArea::vertical()
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for item in items {
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(320.0, 200.0),
                                            egui::Sense::hover(),
                                        );
                                        hands.push(controls.scene(ui, item, rect));
                                        rects.push(rect);
                                    }
                                });
                                ui.add_space(2000.0);
                            })
                            .state
                            .offset
                            .y;
                    });
                    changed = controls.finish().changed;
                })
                .drop_without_applying_deltas();
            self.values.extend(changed);
            self.rects = rects;
            self.scrolled = scrolled;
            hands
        }

        fn centre(&self, view: usize) -> egui::Pos2 {
            self.rects[view].center()
        }

        /// A press of `button` at `at`, a move by `by` in two passes, and a release there: the hands of the passes.
        fn drag(
            &mut self,
            at: egui::Pos2,
            by: egui::Vec2,
            button: egui::PointerButton,
        ) -> Vec<Vec<Hand>> {
            let pointer = |pos, pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let mut passes = vec![
                self.pass(vec![egui::Event::PointerMoved(at)]),
                self.pass(vec![pointer(at, true)]),
            ];
            for step in [0.5, 1.0] {
                passes.push(self.pass(vec![egui::Event::PointerMoved(at + by * step)]));
            }
            passes.push(self.pass(vec![pointer(at + by, false)]));
            passes
        }

        /// The wheel turned by `dy` points at the pointer, with `modifiers` held, as a touchpad turns it.
        fn wheel(&mut self, dy: f32, modifiers: egui::Modifiers) -> Vec<Hand> {
            let wheel = |delta, phase| egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                phase,
                modifiers,
            };
            let hands = self.pass(vec![
                egui::Event::ModifiersChanged(modifiers),
                wheel(egui::Vec2::ZERO, egui::TouchPhase::Start),
                wheel(egui::vec2(0.0, dy), egui::TouchPhase::Move),
            ]);
            self.pass(vec![
                wheel(egui::Vec2::ZERO, egui::TouchPhase::End),
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ]);
            hands
        }

        /// A key pressed and let go with `modifiers` held: the hands of the pass that pressed it.
        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> Vec<Hand> {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            let hands = self.pass(vec![egui::Event::ModifiersChanged(modifiers), event(true)]);
            self.pass(vec![
                event(false),
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ]);
            hands
        }

        fn number(&self, name: &str) -> f64 {
            match self.values.get(&Id::new(name).unwrap()) {
                Some(StateValue::Number(number)) => *number,
                other => panic!("`{name}` is {other:?}"),
            }
        }
    }

    #[test]
    fn a_view_follows_the_values_its_camera_names_both_ways_and_two_views_naming_them_turn_together()
     {
        let mut bench = Bench::new(
            vec![
                view(
                    "a",
                    serde_json::json!({"yaw": "yaw", "pitch": "pitch", "distance": "far"}),
                    None,
                ),
                view(
                    "b",
                    serde_json::json!({"yaw": "yaw", "pitch": "pitch"}),
                    None,
                ),
            ],
            serde_json::json!({"yaw": 170, "pitch": 20, "far": 4}),
        );
        let hands = bench.pass(Vec::new());
        assert_eq!(
            (
                hands[0].camera.yaw,
                hands[0].camera.pitch,
                hands[0].camera.distance
            ),
            (Some(170.0), Some(20.0), Some(4.0))
        );
        assert_eq!(hands[1].camera.distance, None, "b frames its distance");

        // A drag to the left turns the scene with the hand: the yaw grows past 180 and is written wrapped.
        let passes = bench.drag(
            bench.centre(0),
            egui::vec2(-40.0, 0.0),
            egui::PointerButton::Primary,
        );
        let yaw = bench.number("yaw");
        assert!((-180.0..-150.0).contains(&yaw), "{yaw}");
        assert_eq!(bench.number("pitch"), 20.0, "a level drag keeps the pitch");
        assert_eq!(bench.number("far"), 4.0);
        // In each pass, the view drawn after the one turned shows the values as it left them.
        for hands in &passes {
            assert_eq!(hands[0].camera.yaw, hands[1].camera.yaw);
        }
        // A drag down raises the camera, held at 89 degrees.
        bench.drag(
            bench.centre(1),
            egui::vec2(0.0, 150.0),
            egui::PointerButton::Primary,
        );
        assert_eq!(bench.number("pitch"), scene::MAX_PITCH);
        // A pan moves the target of each view's own, and no value: neither names its target.
        let panned = bench.drag(
            bench.centre(0),
            egui::vec2(30.0, 0.0),
            egui::PointerButton::Secondary,
        );
        let target = panned.last().unwrap()[0].camera.target;
        assert!(
            target.iter().all(Option::is_some) && target != [Some(0.0); 3],
            "{target:?}"
        );
        assert_eq!(bench.number("pitch"), scene::MAX_PITCH);

        // A double-click brings the values back to their starting values, as the person's change.
        let at = bench.centre(0);
        for _ in 0..2 {
            for pressed in [true, false] {
                bench.pass(vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }
        assert_eq!(
            (
                bench.number("yaw"),
                bench.number("pitch"),
                bench.number("far")
            ),
            (170.0, 20.0, 4.0)
        );
        assert_eq!(
            bench.pass(Vec::new())[0].camera.target,
            [None; 3],
            "its own pan goes too"
        );

        // With the keyboard, reached with Tab: the arrows turn it as a drag that way, + zooms, Home goes back.
        bench.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert!(
            bench.pass(Vec::new())[0].focused,
            "Tab reaches the first view"
        );
        bench.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert!(
            (bench.number("yaw") - 160.0).abs() < 1e-9,
            "{}",
            bench.number("yaw")
        );
        bench.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert!((bench.number("pitch") - 30.0).abs() < 1e-9);
        bench.key(egui::Key::Plus, egui::Modifiers::NONE);
        assert!((bench.number("far") - 3.2).abs() < 1e-9);
        let panned = bench.key(egui::Key::ArrowLeft, egui::Modifiers::SHIFT);
        assert!(
            (bench.number("yaw") - 160.0).abs() < 1e-9,
            "Shift and an arrow pan"
        );
        assert_ne!(panned[0].camera.target, [None; 3]);
        bench.key(egui::Key::Home, egui::Modifiers::NONE);
        assert_eq!(
            (
                bench.number("yaw"),
                bench.number("pitch"),
                bench.number("far")
            ),
            (170.0, 20.0, 4.0)
        );
    }

    #[test]
    fn a_camera_of_numbers_is_turned_in_the_window_alone_and_the_plain_wheel_zooms_only_after_a_press()
     {
        let numbers = serde_json::json!({"yaw": 0, "pitch": 0, "distance": 5});
        let mut bench = Bench::new(
            vec![
                view("own", numbers.clone(), None),
                view("off", serde_json::json!({"yaw": "yaw"}), Some(false)),
            ],
            serde_json::json!({"yaw": 0}),
        );
        let distance = |hands: &[Hand]| hands[0].camera.distance.unwrap();

        // The plain wheel over a view not pressed on scrolls the page, and leaves the view as it is.
        bench.pass(vec![egui::Event::PointerMoved(bench.centre(0))]);
        let hands = bench.wheel(-30.0, egui::Modifiers::NONE);
        assert_eq!(bench.scrolled, 30.0, "the page scrolled");
        assert_eq!(distance(&hands), 5.0);
        // Ctrl and the wheel always zoom, and scroll nothing.
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        let hands = bench.wheel(-30.0, ctrl);
        assert!(distance(&hands) > 5.0, "{}", distance(&hands));
        assert_eq!(bench.scrolled, 30.0);
        // Once pressed on, the plain wheel zooms it, and the page stays.
        let at = bench.centre(0);
        for pressed in [true, false] {
            bench.pass(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        let before = distance(&bench.pass(Vec::new()));
        let hands = bench.wheel(40.0, egui::Modifiers::NONE);
        assert!(distance(&hands) < before, "{} {before}", distance(&hands));
        assert_eq!(bench.scrolled, 30.0, "the wheel was the view's");
        // Until the pointer leaves it: back over it, the wheel scrolls the page again.
        bench.pass(vec![egui::Event::PointerMoved(egui::pos2(790.0, 390.0))]);
        bench.pass(vec![egui::Event::PointerMoved(bench.centre(0))]);
        let kept = distance(&bench.wheel(-20.0, egui::Modifiers::NONE));
        assert_eq!(bench.scrolled, 50.0);

        // A drag turns the window's own camera, and no value: the item stays as it is.
        bench.drag(
            bench.centre(0),
            egui::vec2(-50.0, 0.0),
            egui::PointerButton::Primary,
        );
        let hands = bench.pass(Vec::new());
        assert!(hands[0].camera.yaw.unwrap() > 0.0, "{:?}", hands[0].camera);
        assert_eq!(hands[0].camera.distance, Some(kept));
        assert_eq!(bench.number("yaw"), 0.0);
        // A view whose `orbit` is false takes nothing: its value stays.
        bench.drag(
            bench.centre(1),
            egui::vec2(-50.0, 0.0),
            egui::PointerButton::Primary,
        );
        assert_eq!(bench.number("yaw"), 0.0);
        // The camera put anew starts where it says, the window's turn of the old one gone.
        bench.items[0] = view(
            "own",
            serde_json::json!({"yaw": 0, "pitch": 0, "distance": 6}),
            None,
        );
        let hands = bench.pass(Vec::new());
        assert_eq!(
            (hands[0].camera.yaw, hands[0].camera.distance),
            (Some(0.0), Some(6.0))
        );
    }
}
