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
//! And how the board stands with the agent of its session (canvas #46), on the window's page and the stand-in's, not
//! on a snapshot's: the mark of each item whose latest send waits or was just read, and whether each of the person's
//! entries and notes was read ([`Controls::with_heard`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use bevy_egui::egui;
use symbios_canvas_protocol::action::key_binding;
use symbios_canvas_protocol::control::{
    Button, Choice, ChoiceStyle, Field, Number, Slider, Toggle, shown,
};
use symbios_canvas_protocol::{
    Control, Expression, HeldContent, HeldItem, Id, Keys, Live, MAX_LABEL_BYTES, Point, State,
    StateValue,
};

use crate::actions::{Run, Trigger};
use crate::draw::Placed;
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
    /// The board's session, which a feed's field names; none on a page drawn without feeds.
    session: Option<&'v Id>,
    /// The board's feeds, by their items' ids; none on a page drawn without them.
    feeds: Option<&'v Feeds>,
    /// The lines sent in the pass in the fields of feeds, in order, each with its feed's id.
    said: Vec<(Id, String)>,
    /// How the board stands with the agent of its session; none on a page that does not show it, as a snapshot's.
    heard: Option<&'v Heard>,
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
    /// The lines sent in the fields of feeds, in order, each with its feed's id: the person's in the window, or the
    /// stand-in's ([`Controls::say`]).
    pub said: Vec<(Id, String)>,
}

impl<'v> Controls<'v> {
    /// The controls of a page whose changes count, as the window's and the stand-in's do, showing `values`; `salt`
    /// names the board, so that its widgets keep apart from other boards' in the same egui context.
    pub fn live(values: &'v State, salt: egui::Id) -> Self {
        Self {
            values,
            live: true,
            salt,
            changed: State::new(),
            pressed: Vec::new(),
            keys: None,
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
            session: None,
            feeds: None,
            said: Vec::new(),
            heard: None,
        }
    }

    /// The controls of a page that takes no input, as a snapshot's: they show `values`, and change nothing.
    pub fn still(values: &'v State) -> Self {
        Self {
            live: false,
            ..Self::live(values, egui::Id::new("still"))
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
            said: self.said,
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

    /// The number `name` holds in the pass, as a `pages` node turns on it; none when it holds no number.
    pub fn page_number(&self, name: &Id) -> Option<f64> {
        self.number_of(name)
    }

    /// The value of `expression` with the values as the pass has them: as a control changed them earlier in the
    /// pass, or as they were; borrowed where it can be ([`Expression::evaluate`]). None when it has none.
    fn eval<'e>(&'e self, expression: &'e Expression) -> Option<Cow<'e, StateValue>> {
        expression.evaluate(&|name| self.value(name))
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
    pub fn shows(&self, live: &Live) -> Guard {
        self.guard(live.shown.as_ref())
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

    /// The title `item` shows ([`Controls::words_of`]).
    pub fn title_of(&self, item: &HeldItem) -> Option<String> {
        self.words_of(item.live.title.as_ref(), item.title.as_ref())
    }

    /// The caption `item` shows ([`Controls::words_of`]).
    pub fn caption_of(&self, item: &HeldItem) -> Option<String> {
        self.words_of(item.live.caption.as_ref(), item.caption.as_ref())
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
            | Control::Field(Field { label, .. }) => label.as_ref(),
        };
        let label = match self.live_words(item.live.label.as_ref()) {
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
        };
        let (rect, reached) = match &item.live.enabled {
            None => draw(self, ui),
            Some(enabled) => {
                let guard = self.guard(Some(enabled));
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
    /// widget had the keyboard as the pass began, so that a key typed into a field, the Enter that sends from it, or
    /// a key a focused button or slider takes, runs nothing more. A key held down runs its actions once, not again as
    /// it repeats.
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
                    } if !modifiers.alt => Some(key_binding(
                        modifiers.ctrl,
                        modifiers.shift,
                        &format!("{key:?}"),
                    )),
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
}
