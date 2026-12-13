//! Drawings as the window draws them (canvas #48): a drawing's shapes made ready once, by the loaders, in the
//! drawing's own units ([`ShownDrawing`]), then scaled to their place and painted in each pass ([`paint`]), and found
//! under the pointer for a click or a tip ([`Placed`]).
//!
//! A drawing is drawn at its size, or its view's width and height taken as points, held to [`DISPLAY_SIDE`] on its
//! longer side as an image is, and narrowed to the board ([`drawn_size`]); its view is fitted into that place and
//! centred, as SVG's default `xMidYMid meet` fits a view box ([`Fit`]). The window, a snapshot, a click and the
//! pointer all place it so.
//!
//! Making a drawing ready does what does not change from one pass to the next. Each group's move, turn and scale
//! is applied as SVG applies them, so every point is in the view's units; arcs, circles, rounded corners and curves
//! are cut into straight pieces fine enough for the size the drawing is drawn at, which it never passes
//! ([`FLATNESS`]), and coarser where the points they would make pass [`MOST_DRAWN_POINTS`], which are counted first,
//! without making them ([`drawn_points`]); and each fill is cut into triangles. egui's painter fills a convex path only, smoothed at its edge,
//! so a convex fill is painted so; a concave one, a polygon, a closed curve, an arc's band or a slice past 180
//! degrees, is painted as a mesh of its triangles, whose edges egui does not smooth, with a hairline of the fill's
//! colour round it, which it does, when it has no stroke. A polygon's triangles come from ear clipping
//! ([`ear_clip`]), sound on points in a line and points given twice; a band is cut as the strip between its two arcs,
//! and a slice as the fan from its centre, which are exact.
//!
//! A stroke's width is in the drawing's units, scaled with the drawing and its groups: by the square root of the
//! magnitude of a group's scale's determinant, so that a scale of two numbers widens a line by their geometric mean,
//! the width that keeps its area. A text's size is scaled the same way, and it turns with its groups; its height on
//! the page is held to [`TEXT_POINTS`], and to whole half points, so that resizing the window does not make egui lay
//! its glyphs out at a new size in every pass. A text with a `background` is painted on a patch of it, round its
//! words as egui lays them out, larger by [`PATCH_MARGIN`] of their height on each side and turned with them, so that
//! no writer has to guess how wide its words come out; a click on the patch falls on the text. A line or a polyline has no area: a fill does not fill it, and does not
//! keep it from being stroked in the theme's text colour. A path of fewer than two points apart on the page, and a
//! text whose size is not finite, are passed over, so that nothing epaint cannot draw reaches it.
//!
//! A board's tracks (canvas #50) move a drawing's shapes by their ids ([`Motion`]): a shape's `shown`, `opacity`,
//! `fill`, `stroke` and `stroke_width`, and a group's `move`, `turn` and `scale`. The drawing is made ready for the
//! tracks that move it, once, as for no track: a group a track moves is a joint, whose shapes are made ready in its
//! own units, their curves cut fine enough for the largest scale its track's keys reach, up to [`MOST_CUT_SCALE`],
//! and the groups round it, and placed by its transform in each pass, worked out from the values the tracks give then
//! ([`paint`]). A style a track moves is read from its value as the shape is painted; a colour goes from key to key
//! in linear light, after each is shaded for the theme, and an arrow's heads are made again for a width a track
//! moves. A pass draws, clicks and finds tips at the place and in the style the values give ([`Frame`]); a shape a
//! track hides is neither painted nor found, nor is a text a joint's scale shrinks to nothing.

use std::collections::HashMap;
use std::sync::Arc;

use bevy_egui::egui;
use symbios_canvas_protocol::draw::{Align, Arrow, Geometry, TEXT_SIZE, Valign};
use symbios_canvas_protocol::track::{KeyValue, Sample, Track};
use symbios_canvas_protocol::{Color, Drawing, Id, Shape};

use crate::shown::DISPLAY_SIDE;
use crate::styled::shade;

/// The most a curve strays from the straight pieces it is drawn with, in points at the size the drawing is drawn at,
/// its largest: a quarter of a point keeps a circle round at any size the board narrows it to.
pub const FLATNESS: f64 = 0.25;

/// The most straight pieces one arc or curve is cut into, however large it is drawn.
const MOST_PIECES: usize = 2_048;

/// The most points a drawing is drawn with, its given points and those its arcs, circles, rounded corners and curves
/// are cut into together: past it, they are cut coarser ([`ShownDrawing::of`]), so that no drawing makes a frame
/// paint more.
pub const MOST_DRAWN_POINTS: usize = 250_000;

/// The largest scale a track's keys make a group's curves ready for: one scaled past it shows their pieces, so that a
/// key's size alone cannot make every curve of the drawing coarser to keep within [`MOST_DRAWN_POINTS`].
const MOST_CUT_SCALE: f64 = 64.0;

/// The tallest and the least a drawing's text is drawn, in points: egui keeps the glyphs of every size it lays out,
/// so a text of a huge size is drawn at this one.
pub const TEXT_POINTS: [f32; 2] = [1.0, 400.0];

/// How far from a shape's stroke a press still counts as on it, in points.
pub const HIT_POINTS: f64 = 3.0;

/// How far a text's patch reaches past its words on each side, and the radius of its corners, as a share of the
/// words' height on the page: enough to read as a patch round them, which a quarter of the height is.
pub const PATCH_MARGIN: f32 = 0.25;

/// A point of the drawing, in its units.
type Point = [f64; 2];

/// An affine map of the plane, as SVG's `matrix(a, b, c, d, e, f)`: `(x, y)` goes to `(a x + c y + e, b x + d y + f)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform([f64; 6]);

impl Transform {
    /// The map that leaves every point where it is.
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self` after `then` is applied first: the map of a group inside `self`'s.
    fn then(self, then: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = then.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    /// The map of a group's `move`, `turn` and `scale`, applied as SVG's `translate`, `rotate` and `scale`, in that
    /// order: the scale first on a point, then the turn, then the move.
    pub fn of_group(moved: Option<[f64; 2]>, turn: Option<f64>, scale: Option<[f64; 2]>) -> Self {
        let [dx, dy] = moved.unwrap_or([0.0, 0.0]);
        let (sin, cos) = turn.unwrap_or(0.0).to_radians().sin_cos();
        let [sx, sy] = scale.unwrap_or([1.0, 1.0]);
        Self([1.0, 0.0, 0.0, 1.0, dx, dy])
            .then(Self([cos, sin, -sin, cos, 0.0, 0.0]))
            .then(Self([sx, 0.0, 0.0, sy, 0.0, 0.0]))
    }

    /// Where `point` goes.
    pub fn apply(self, [x, y]: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }

    /// How much it scales a width: the square root of its determinant's magnitude.
    fn width_scale(self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        (a * d - b * c).abs().sqrt()
    }

    /// The most it stretches a length, along either axis: what a flatness in the view's units is divided by to give
    /// the flatness in a group's own.
    fn stretch(self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        a.hypot(b).max(c.hypot(d))
    }

    /// The angle it turns the x axis by, in radians, clockwise on the page.
    fn angle(self) -> f64 {
        self.0[1].atan2(self.0[0])
    }

    /// The angle the direction `angle`, in radians, is turned to: a text's angle in a joint's units on the page.
    fn turned(self, angle: f64) -> f64 {
        let [a, b, c, d, ..] = self.0;
        let (sin, cos) = angle.sin_cos();
        (b * cos + d * sin).atan2(a * cos + c * sin)
    }

    /// The map that undoes it; none for one that flattens the plane, as a scale of 0 does.
    fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let [ia, ib, ic, id] = [d / det, -b / det, -c / det, a / det];
        Some(Self([
            ia,
            ib,
            ic,
            id,
            -(ia * e + ic * f),
            -(ib * e + id * f),
        ]))
    }
}

/// A property of a drawing's shape a track moves (canvas #50), in the order a [`Motion`] lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Moves {
    Shown,
    Opacity,
    Fill,
    Stroke,
    StrokeWidth,
    Move,
    Turn,
    Scale,
}

impl Moves {
    /// The property `name` names; none for another.
    pub fn of(name: &str) -> Option<Self> {
        Some(match name {
            "shown" => Self::Shown,
            "opacity" => Self::Opacity,
            "fill" => Self::Fill,
            "stroke" => Self::Stroke,
            "stroke_width" => Self::StrokeWidth,
            "move" => Self::Move,
            "turn" => Self::Turn,
            "scale" => Self::Scale,
            _ => return None,
        })
    }
}

/// One property of one shape a track moves, as a drawing is made ready for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Slot {
    /// The shape's id.
    pub shape: Id,
    pub moves: Moves,
    /// For a `scale`, the most its keys stretch along either axis, at most [`MOST_CUT_SCALE`], as the bits of an
    /// `f64`: a joint's curves are cut fine enough for it. 0 for the other properties.
    reach: u64,
}

/// What a board's tracks move in one drawing: each shape's property a track moves, in order. A drawing is made ready
/// for it, once, and the window keeps one drawing made ready for each motion it is drawn with; the values of a pass
/// are given in its order ([`Moved`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Motion(pub Vec<Slot>);

impl Motion {
    /// The motion of `tracks`, those of a board that move shapes of one drawing; none when no track moves a shape.
    pub fn of<'t>(tracks: impl IntoIterator<Item = &'t Track>) -> Option<Self> {
        let mut slots: Vec<Slot> = tracks
            .into_iter()
            .filter_map(|track| {
                let moves = Moves::of(&track.property)?;
                let reach = match moves {
                    Moves::Scale => track
                        .keys
                        .iter()
                        .filter_map(|key| key.value.pair())
                        .map(|[x, y]| x.abs().max(y.abs()))
                        .filter(|reach| reach.is_finite())
                        .fold(0.0_f64, f64::max)
                        .min(MOST_CUT_SCALE)
                        .to_bits(),
                    _ => 0,
                };
                Some(Slot {
                    shape: track.shape.clone()?,
                    moves,
                    reach,
                })
            })
            .collect();
        slots.sort_by(|a, b| (&a.shape, a.moves).cmp(&(&b.shape, b.moves)));
        slots.dedup_by(|a, b| a.shape == b.shape && a.moves == b.moves);
        (!slots.is_empty()).then_some(Self(slots))
    }
}

/// What a track gives a drawing's shape, or a scene's node or camera, in a pass: true or false, a number, a point, a
/// scene's point of three numbers (canvas #56), or the way from one colour to another, and how far along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moved {
    Bool(bool),
    Number(f64),
    Point([f64; 2]),
    Triple([f64; 3]),
    Colour(Color, Color, f32),
}

impl Moved {
    /// What `sample`, a track's value, gives a shape; none for a value a shape's property does not take, which the
    /// checks of a document keep from coming.
    pub fn of(sample: Sample<'_>) -> Option<Self> {
        let colour = |value: &KeyValue| match value {
            KeyValue::Text(text) => Color::parse(text),
            _ => None,
        };
        Some(match sample {
            Sample::At(KeyValue::Bool(value)) => Self::Bool(*value),
            Sample::At(KeyValue::Number(value)) => Self::Number(*value),
            Sample::At(KeyValue::Point(value)) => Self::Point(*value),
            Sample::At(KeyValue::Triple(value)) => Self::Triple(*value),
            Sample::At(text @ KeyValue::Text(_)) => {
                let colour = colour(text)?;
                Self::Colour(colour, colour, 0.0)
            }
            Sample::Between(KeyValue::Number(from), KeyValue::Number(to), t) => {
                Self::Number(from + (to - from) * t)
            }
            Sample::Between(from, to, t) => match (from.pair(), to.pair()) {
                (Some([x1, y1]), Some([x2, y2])) => {
                    Self::Point([x1 + (x2 - x1) * t, y1 + (y2 - y1) * t])
                }
                _ => match (from.triple(), to.triple()) {
                    (Some(from), Some(to)) => {
                        Self::Triple([0, 1, 2].map(|axis| from[axis] + (to[axis] - from[axis]) * t))
                    }
                    _ => Self::Colour(colour(from)?, colour(to)?, t as f32),
                },
            },
        })
    }

    fn bool(self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(value),
            _ => None,
        }
    }

    /// Its number, when it is a finite one.
    pub fn number(self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(value).filter(|value| value.is_finite()),
            _ => None,
        }
    }

    fn pair(self) -> Option<[f64; 2]> {
        match self {
            Self::Number(value) => Some([value, value]),
            Self::Point(point) => Some(point),
            _ => None,
        }
        .filter(|[x, y]| x.is_finite() && y.is_finite())
    }

    /// The colour on the theme `visuals`: the two shaded for it, and mixed in linear light.
    pub fn colour(self, dark: bool) -> Option<egui::Color32> {
        let Self::Colour(from, to, t) = self else {
            return None;
        };
        let (from, to) = (shade(from, dark), shade(to, dark));
        if t <= 0.0 {
            return Some(from);
        }
        let t = t.min(1.0);
        Some(egui::Color32::from(
            egui::Rgba::from(from) * (1.0 - t) + egui::Rgba::from(to) * t,
        ))
    }
}

/// The size a drawing of the view `view`, given the size `size` or none, is drawn at before the board narrows it, in
/// points: `size`, or the view's width and height taken as points, held to [`DISPLAY_SIDE`] on its longer side,
/// keeping its shape, as an image is. The window and a snapshot place it at this size narrowed to the board
/// ([`crate::shown`]), and it is made ready for this size, the largest it is drawn at ([`ShownDrawing::of`]).
pub fn drawn_size(view: [f64; 4], size: Option<[f64; 2]>) -> [f64; 2] {
    let [width, height] = size.unwrap_or([view[2], view[3]]);
    let factor = (f64::from(DISPLAY_SIDE) / width.max(height).max(f64::MIN_POSITIVE)).min(1.0);
    [width * factor, height * factor]
}

/// How a drawing's view is fitted into its place on the page, as SVG's default, `xMidYMid meet`, fits a view box:
/// scaled by the smaller of the place's width over the view's and its height over the view's, so that the whole view
/// shows and keeps its shape, and centred in the place. Making the drawing ready, painting it, and finding the spot
/// and the shape under the pointer all take it from here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// The view, `[x, y, w, h]` in the drawing's units.
    view: [f64; 4],
    /// Points on the page a unit of the drawing is.
    scale: f64,
    /// Where on the page the view's top left corner is.
    origin: [f64; 2],
}

impl Fit {
    /// The view `view` fitted into the place `[x, y, w, h]` on the page, in points.
    pub fn new(view: [f64; 4], [x, y, width, height]: [f64; 4]) -> Self {
        let scale = (width / view[2]).min(height / view[3]).max(0.0);
        Self {
            view,
            scale,
            origin: [
                x + (width - view[2] * scale) / 2.0,
                y + (height - view[3] * scale) / 2.0,
            ],
        }
    }

    /// The view `view` fitted into `place`.
    pub fn into_rect(view: [f64; 4], place: egui::Rect) -> Self {
        Self::new(
            view,
            [
                f64::from(place.min.x),
                f64::from(place.min.y),
                f64::from(place.width()),
                f64::from(place.height()),
            ],
        )
    }

    /// Points on the page a unit of the drawing is.
    pub fn scale(self) -> f64 {
        self.scale
    }

    /// Where the point `point` of the drawing is on the page.
    pub fn on_page(self, [x, y]: Point) -> egui::Pos2 {
        egui::pos2(
            (self.origin[0] + (x - self.view[0]) * self.scale) as f32,
            (self.origin[1] + (y - self.view[1]) * self.scale) as f32,
        )
    }

    /// The spot `at` of the page in the drawing's units.
    pub fn in_units(self, at: egui::Pos2) -> Point {
        [
            self.view[0] + (f64::from(at.x) - self.origin[0]) / self.scale,
            self.view[1] + (f64::from(at.y) - self.origin[1]) / self.scale,
        ]
    }
}

/// A stroke as it is made ready: its colour, or the theme's text colour, and its width in the view's units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stroke {
    color: Option<Color>,
    width: f64,
}

/// A filled area: its outline, and the triangles that cover it, three indices into the outline each; and whether it
/// is convex, which egui's painter fills smoothed.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub outline: Vec<Point>,
    pub triangles: Vec<[u32; 3]>,
    pub convex: bool,
}

/// What one shape draws, in the view's units.
#[derive(Debug, Clone, PartialEq)]
enum Form {
    /// A line, an outline or a filled area, with arrows' heads.
    Path {
        /// The lines the stroke draws, each with whether it closes.
        lines: Vec<(Vec<Point>, bool)>,
        /// The area the fill fills.
        area: Option<Area>,
        /// The arrows' heads, each a triangle filled in the stroke's colour.
        heads: Vec<[Point; 3]>,
    },
    /// One line of words.
    Text {
        words: String,
        at: Point,
        /// Its height in the view's units.
        size: f64,
        /// How far it turns, in radians, clockwise.
        angle: f64,
        align: Align,
        valign: Valign,
        /// The colour of the patch behind its words, when it has one.
        background: Option<Color>,
    },
}

/// One shape made ready: what it draws and how, and what a click and the pointer find of it. In a joint, its points,
/// its stroke's width and its text's size and angle are in the joint's units.
#[derive(Debug, Clone, PartialEq)]
struct Ready {
    form: Form,
    stroke: Option<Stroke>,
    fill: Option<Color>,
    opacity: f32,
    /// The id a click on it names: its own, or its innermost group's that has one.
    named: Option<Id>,
    /// The words the pointer over it shows: its own, or its innermost group's that has some.
    tip: Option<Arc<str>>,
    /// What tracks move of it, when any does; none for the shapes of a drawing no track moves.
    motion: Option<Box<ShapeMotion>>,
}

/// What tracks move of one shape: by the places of their values in a pass's ([`Motion`]).
#[derive(Debug, Clone, Default, PartialEq)]
struct ShapeMotion {
    /// The joint it is in, its innermost; none outside every joint.
    joint: Option<u16>,
    /// The `shown` of it and its groups that tracks move: it is drawn while each gives true.
    shown: Vec<u16>,
    /// The `opacity` of it and its groups that tracks move, by which its own is multiplied.
    opacity: Vec<u16>,
    /// The fill it takes from a track, in place of [`Ready::fill`].
    fill: Option<u16>,
    /// The stroke's colour it takes from a track, in place of the [`Stroke`]'s.
    stroke: Option<u16>,
    /// The stroke's width it takes from a track, with what its groups inside the joint scale a width by.
    width: Option<(u16, f64)>,
    /// The line an arrow's heads are made on, with the arrow, when a track moves the stroke's width: the heads are
    /// made again for the width a pass gives.
    line: Option<(Vec<Point>, Arrow)>,
}

/// A part of a joint's map: as its group gives it, or by a track, at the place of its value in a pass's.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part<T> {
    Given(T),
    Tracked(u16),
}

/// A group a track moves: the map from its parent's units to the place of the group, where no track moves anything,
/// and its own move, turn and scale, each as given or by a track.
#[derive(Debug, Clone, PartialEq)]
struct Joint {
    parent: Option<u16>,
    pre: Transform,
    moved: Part<Option<[f64; 2]>>,
    turn: Part<Option<f64>>,
    scale: Part<Option<[f64; 2]>>,
}

/// A drawing made ready to draw: its view, and each shape of it in the order it is drawn, groups gone, in the view's
/// units, or in the units of the joint it is in; with the joints, parents first, and the motion it was made for.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownDrawing {
    view: [f64; 4],
    shapes: Vec<Ready>,
    joints: Vec<Joint>,
    motion: Motion,
}

/// Where a shape's style comes from: none given, given, or a track, at the place of its value in a pass's.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Source<T> {
    None,
    Given(T),
    Tracked(u16),
}

impl<T: Copy> Source<T> {
    /// It, or `outer` where it gives nothing.
    fn or(self, outer: Self) -> Self {
        match self {
            Self::None => outer,
            given => given,
        }
    }

    fn is_none(self) -> bool {
        matches!(self, Self::None)
    }

    fn given(self) -> Option<T> {
        match self {
            Self::Given(value) => Some(value),
            _ => None,
        }
    }

    fn tracked(self) -> Option<u16> {
        match self {
            Self::Tracked(at) => Some(at),
            _ => None,
        }
    }
}

/// What a group gives the shapes in it: its map, from the units of the joint it is in, and what they take from it
/// where they give none.
#[derive(Clone)]
struct Inherited {
    transform: Transform,
    stroke: Source<Color>,
    stroke_width: Source<f64>,
    fill: Source<Color>,
    tip: Option<Arc<str>>,
    opacity: f64,
    named: Option<Id>,
    /// The innermost joint, and the most its map, and those of the joints round it, stretch a length.
    joint: Option<u16>,
    reach: f64,
    /// The `shown` and `opacity` tracks of the groups round the shape.
    shown: Vec<u16>,
    opacities: Vec<u16>,
}

impl ShownDrawing {
    /// `drawing` made ready, its curves cut fine enough for its drawn size ([`drawn_size`]), the largest the window
    /// draws it at, or coarser, fourfold at a time, while the points they would make pass [`MOST_DRAWN_POINTS`]
    /// ([`drawn_points`]).
    pub fn of(drawing: &Drawing) -> Self {
        Self::moved_by(drawing, &Motion::default())
    }

    /// `drawing` made ready as [`ShownDrawing::of`] makes it, for `motion`, the tracks that move it: each group a
    /// track moves a joint ([`Joint`]), whose shapes are made ready in its own units, cut fine enough for the largest
    /// scale its keys and the joints round it reach; and each shape's style a track moves taken from its value in a
    /// pass ([`ShapeMotion`]). A slot whose shape the drawing lacks, or whose property its shape does not take, moves
    /// nothing.
    pub fn moved_by(drawing: &Drawing, motion: &Motion) -> Self {
        let mut slots: HashMap<&str, Vec<(Moves, u16)>> = HashMap::new();
        for (at, slot) in motion.0.iter().enumerate() {
            if let Ok(at) = u16::try_from(at) {
                slots
                    .entry(slot.shape.as_str())
                    .or_default()
                    .push((slot.moves, at));
            }
        }
        let scaled = |shape: &Shape| -> Option<f64> {
            let at = slot_of(&slots, shape, Moves::Scale)?;
            Some(f64::from_bits(motion.0[usize::from(at)].reach))
        };
        let [width, height] = drawn_size(drawing.view, drawing.size);
        // A view unit is this many points at the drawn size.
        let points = Fit::new(drawing.view, [0.0, 0.0, width, height])
            .scale()
            .max(f64::MIN_POSITIVE);
        let mut flatness = FLATNESS / points;
        // Each round cuts every curve about half as fine; past the least pieces a curve takes, a round changes
        // nothing, so a drawing whose least is within the budget, as every drawing's is, ends well before the last.
        for _ in 0..64 {
            if drawn_points(&drawing.shapes, Transform::IDENTITY, flatness, &scaled)
                <= MOST_DRAWN_POINTS
            {
                break;
            }
            flatness *= 4.0;
        }
        let mut made = Making {
            slots: &slots,
            motion,
            flatness,
            shapes: Vec::new(),
            joints: Vec::new(),
        };
        made.all(&drawing.shapes, &Inherited::top());
        Self {
            view: drawing.view,
            shapes: made.shapes,
            joints: made.joints,
            motion: motion.clone(),
        }
    }

    /// The motion it was made ready for, in whose order a pass gives the tracks' values ([`paint`]).
    pub fn motion(&self) -> &Motion {
        &self.motion
    }

    /// Where each joint is in a pass whose tracks give `values`: its map from its units to the view's.
    fn poses(&self, values: &[Option<Moved>]) -> Vec<Transform> {
        let value = |at: u16| values.get(usize::from(at)).copied().flatten();
        let mut poses: Vec<Transform> = Vec::with_capacity(self.joints.len());
        for joint in &self.joints {
            let outer = joint
                .parent
                .and_then(|parent| poses.get(usize::from(parent)).copied())
                .unwrap_or(Transform::IDENTITY);
            let moved = match joint.moved {
                Part::Given(given) => given,
                Part::Tracked(at) => value(at).and_then(Moved::pair),
            };
            let turn = match joint.turn {
                Part::Given(given) => given,
                Part::Tracked(at) => value(at).and_then(Moved::number),
            };
            let scale = match joint.scale {
                Part::Given(given) => given,
                Part::Tracked(at) => value(at).and_then(Moved::pair),
            };
            poses.push(
                outer
                    .then(joint.pre)
                    .then(Transform::of_group(moved, turn, scale)),
            );
        }
        poses
    }

    /// About how many bytes it holds.
    pub fn bytes(&self) -> usize {
        self.joints.len() * size_of::<Joint>()
            + self
                .shapes
                .iter()
                .map(|shape| {
                    size_of::<Ready>()
                        + shape.motion.as_ref().map_or(0, |motion| {
                            size_of::<ShapeMotion>()
                                + (motion.shown.len() + motion.opacity.len()) * 2
                                + motion.line.as_ref().map_or(0, |(line, _)| line.len() * 16)
                        })
                        + match &shape.form {
                            Form::Path { lines, area, heads } => {
                                lines
                                    .iter()
                                    .map(|(points, _)| points.len() * 16)
                                    .sum::<usize>()
                                    + area.as_ref().map_or(0, |area| {
                                        area.outline.len() * 16 + area.triangles.len() * 12
                                    })
                                    + heads.len() * 48
                            }
                            Form::Text { words, .. } => words.len(),
                        }
                        + shape.tip.as_ref().map_or(0, |tip| tip.len())
                })
                .sum::<usize>()
    }

    /// Whether any of its shapes shows a tip.
    pub fn has_tips(&self) -> bool {
        self.shapes.iter().any(|shape| shape.tip.is_some())
    }
}

/// The colour `given` names, which a check found to keep the rules.
fn color(given: Option<&String>) -> Option<Color> {
    given.and_then(|given| Color::parse(given))
}

/// The place of the value of the track that moves `moves` of `shape`, in a pass's, by its id; none when none does.
fn slot_of(slots: &HashMap<&str, Vec<(Moves, u16)>>, shape: &Shape, moves: Moves) -> Option<u16> {
    let id = shape.id.as_deref()?;
    slots
        .get(id)?
        .iter()
        .find(|(given, _)| *given == moves)
        .map(|(_, at)| *at)
}

impl Inherited {
    /// What the drawing gives its shapes outside every group.
    fn top() -> Self {
        Self {
            transform: Transform::IDENTITY,
            stroke: Source::None,
            stroke_width: Source::None,
            fill: Source::None,
            tip: None,
            opacity: 1.0,
            named: None,
            joint: None,
            reach: 1.0,
            shown: Vec::new(),
            opacities: Vec::new(),
        }
    }
}

/// A drawing being made ready ([`ShownDrawing::moved_by`]): the tracks that move it, by the ids of the shapes they
/// move, the flatness its curves are cut to in the view's units, and the shapes and joints made so far.
struct Making<'m> {
    slots: &'m HashMap<&'m str, Vec<(Moves, u16)>>,
    motion: &'m Motion,
    flatness: f64,
    shapes: Vec<Ready>,
    joints: Vec<Joint>,
}

impl Making<'_> {
    /// Makes `shapes` ready, inside groups that give `outer`.
    fn all(&mut self, shapes: &[Shape], outer: &Inherited) {
        for shape in shapes {
            let slot = |moves: Moves| slot_of(self.slots, shape, moves);
            let named = shape
                .id
                .as_deref()
                .and_then(|id| Id::new(id).ok())
                .or_else(|| outer.named.clone());
            let tip = shape
                .tip
                .as_deref()
                .map(Arc::from)
                .or_else(|| outer.tip.clone());
            // A track takes the place of what the shape gives, and of what it would take from its groups.
            let own = |tracked: Option<u16>, given: Option<Color>| match (tracked, given) {
                (Some(at), _) => Source::Tracked(at),
                (None, Some(color)) => Source::Given(color),
                (None, None) => Source::None,
            };
            let mut shown = outer.shown.clone();
            shown.extend(slot(Moves::Shown));
            let mut opacities = outer.opacities.clone();
            let opacity = match slot(Moves::Opacity) {
                Some(at) => {
                    opacities.push(at);
                    outer.opacity
                }
                None => outer.opacity * shape.opacity.unwrap_or(1.0),
            };
            let stroke_width = match (slot(Moves::StrokeWidth), shape.stroke_width) {
                (Some(at), _) => Source::Tracked(at),
                (None, Some(width)) => Source::Given(width),
                (None, None) => Source::None,
            };
            let inherited = Inherited {
                transform: outer.transform,
                stroke: own(slot(Moves::Stroke), color(shape.stroke.as_ref())).or(outer.stroke),
                stroke_width: stroke_width.or(outer.stroke_width),
                fill: own(slot(Moves::Fill), color(shape.fill.as_ref())).or(outer.fill),
                tip,
                opacity,
                named,
                joint: outer.joint,
                reach: outer.reach,
                shown,
                opacities,
            };
            if let Geometry::Group(inner) = &shape.geometry {
                let [moved, turn, scale] = [Moves::Move, Moves::Turn, Moves::Scale].map(slot);
                let group = if moved.is_none() && turn.is_none() && scale.is_none() {
                    Inherited {
                        transform: outer.transform.then(group_map(shape)),
                        ..inherited
                    }
                } else {
                    let given = shape.scale.map(|scale| scale.pair());
                    let reach = match scale {
                        Some(at) => f64::from_bits(self.motion.0[usize::from(at)].reach),
                        None => given.map_or(1.0, |[x, y]| x.abs().max(y.abs())),
                    };
                    let joint = u16::try_from(self.joints.len()).ok();
                    self.joints.push(Joint {
                        parent: outer.joint,
                        pre: outer.transform,
                        moved: moved.map_or(Part::Given(shape.moved), Part::Tracked),
                        turn: turn.map_or(Part::Given(shape.turn), Part::Tracked),
                        scale: scale.map_or(Part::Given(given), Part::Tracked),
                    });
                    Inherited {
                        transform: Transform::IDENTITY,
                        joint,
                        reach: outer.reach * outer.transform.stretch() * reach,
                        ..inherited
                    }
                };
                self.all(inner, &group);
                continue;
            }
            let reach = inherited.reach.max(f64::MIN_POSITIVE);
            self.shapes
                .push(ready(shape, &inherited, self.flatness / reach));
        }
    }
}

/// The map of the group `shape`'s `move`, `turn` and `scale`.
fn group_map(shape: &Shape) -> Transform {
    Transform::of_group(
        shape.moved,
        shape.turn,
        shape.scale.map(|scale| scale.pair()),
    )
}

/// The flatness, in a shape's own units, of `flatness` in the view's, inside groups whose map is `map`.
fn local_flatness(flatness: f64, map: Transform) -> f64 {
    flatness / map.stretch().max(f64::MIN_POSITIVE)
}

/// The radius a rectangle `w` by `h` rounds its corners by, given `radius`: at most half its shorter side.
fn corner_radius(w: f64, h: f64, radius: f64) -> f64 {
    radius.min(w / 2.0).min(h / 2.0).max(0.0)
}

/// How many points `shapes`, inside groups whose map is `map`, are drawn with, cut to `flatness` in the view's units,
/// counted without making them: a line's two, a polyline's or a polygon's own, a text's one, and the points an arc, a
/// circle, a rectangle's rounded corners or a curve is cut into, by the same counts as the cut ([`pieces`],
/// [`bezier_pieces`]), an arc's band twice its curve's and a slice one more, for its centre.
///
/// A group whose scale a track moves, as `scaled` says, is counted at the largest scale its keys reach.
pub fn drawn_points(
    shapes: &[Shape],
    map: Transform,
    flatness: f64,
    scaled: &dyn Fn(&Shape) -> Option<f64>,
) -> usize {
    let local = local_flatness(flatness, map);
    shapes
        .iter()
        .map(|shape| match &shape.geometry {
            Geometry::Group(inner) => {
                let group = match scaled(shape) {
                    Some(reach) => Transform([reach, 0.0, 0.0, reach, 0.0, 0.0]),
                    None => group_map(shape),
                };
                drawn_points(inner, map.then(group), flatness, scaled)
            }
            Geometry::Line(_) => 2,
            Geometry::Polyline(points) | Geometry::Polygon(points) => points.len(),
            Geometry::Text(_) => 1,
            Geometry::Rect([_, _, w, h]) => {
                let radius = corner_radius(*w, *h, shape.radius.unwrap_or(0.0));
                if radius == 0.0 {
                    4
                } else {
                    4 * (pieces(radius, 90.0, local) + 1)
                }
            }
            Geometry::Circle([_, _, r]) => pieces(*r, 360.0, local) + 1,
            Geometry::Arc([_, _, r, from, to]) => {
                let curve = pieces(*r, to - from, local) + 1;
                if shape.inner.is_some() {
                    2 * curve
                } else {
                    curve + 1
                }
            }
            Geometry::Curve(points) => bezier_pieces(points, local) + 1,
        })
        .sum()
}

/// One shape made ready, with what it takes from its groups in `given`.
fn ready(shape: &Shape, given: &Inherited, flatness: f64) -> Ready {
    let map = given.transform;
    // The flatness in the shape's own units, which the map stretches.
    let local = local_flatness(flatness, map);
    let stroke_given = !given.stroke.is_none() || shape.stroke.is_some();
    let is_text = matches!(shape.geometry, Geometry::Text(_));
    // A line or a polyline has no area: a fill, its own or its group's, neither fills it nor changes how it draws.
    let fill_source = if matches!(shape.geometry, Geometry::Line(_) | Geometry::Polyline(_)) {
        Source::None
    } else {
        given.fill
    };
    // A fill a track gives is there at every position: what the shape is made of follows from it as from a given
    // fill, and the colour from the track's value in a pass. The colour kept here is never painted.
    let fill = match fill_source {
        Source::None => None,
        Source::Given(color) => Some(color),
        Source::Tracked(_) => Some(Color::Rgb([0, 0, 0])),
    };
    // A shape with neither stroke nor fill is stroked in the theme's text colour; a text is drawn in its fill.
    let stroke = (!is_text && (stroke_given || fill.is_none())).then(|| Stroke {
        color: given.stroke.given(),
        width: given.stroke_width.given().unwrap_or(1.0) * map.width_scale(),
    });
    let width_moves = stroke.is_some() && given.stroke_width.tracked().is_some();
    let place = |points: Vec<Point>| -> Vec<Point> {
        points.into_iter().map(|point| map.apply(point)).collect()
    };
    let arrow = shape.arrow;
    let mut line_kept = None;
    let mut open = |line: Vec<Point>, area: Option<Area>, arrow: Option<Arrow>, stroke| {
        if let (true, Some(arrow)) = (width_moves, arrow) {
            line_kept = Some((line.clone(), arrow));
        }
        open(line, area, arrow, stroke)
    };
    let form = match &shape.geometry {
        Geometry::Line([x1, y1, x2, y2]) => {
            open(place(vec![[*x1, *y1], [*x2, *y2]]), None, arrow, stroke)
        }
        Geometry::Polyline(points) => open(place(points.clone()), None, arrow, stroke),
        Geometry::Polygon(points) => {
            let outline = place(points.clone());
            closed(outline.clone(), fill.map(|_| area_of(outline)))
        }
        Geometry::Rect([x, y, w, h]) => {
            let outline = place(rounded(*x, *y, *w, *h, shape.radius.unwrap_or(0.0), local));
            closed(outline.clone(), fill.map(|_| convex_area(outline)))
        }
        Geometry::Circle([cx, cy, r]) => {
            let mut outline = place(arc_points([*cx, *cy], *r, 0.0, 360.0, local));
            outline.pop();
            closed(outline.clone(), fill.map(|_| convex_area(outline)))
        }
        Geometry::Arc([cx, cy, r, from, to]) => {
            let curve = arc_points([*cx, *cy], *r, *from, *to, local);
            let round = (*to - *from).abs() >= 360.0;
            match (shape.inner, fill) {
                (None, None) => open(place(curve), None, arrow, stroke),
                (inner, fill) => {
                    let area = arc_area([*cx, *cy], *r, inner, &curve, *to - *from);
                    let area = Area {
                        outline: place(area.outline),
                        ..area
                    };
                    // The outline of what is filled; all the way round, its circles, without the seam between them: a
                    // slice's curve, past its centre, which its outline starts with, or a band's two.
                    let lines = if round {
                        let count = curve.len();
                        match inner {
                            None => vec![(area.outline[1..count].to_vec(), true)],
                            Some(_) => vec![
                                (area.outline[..count - 1].to_vec(), true),
                                (area.outline[count..2 * count - 1].to_vec(), true),
                            ],
                        }
                    } else {
                        vec![(area.outline.clone(), true)]
                    };
                    Form::Path {
                        lines,
                        area: fill.map(|_| area),
                        heads: Vec::new(),
                    }
                }
            }
        }
        Geometry::Curve(points) => {
            let curve = place(bezier(points, local));
            let area = fill.map(|_| area_of(curve.clone()));
            open(curve, area, arrow, stroke)
        }
        Geometry::Text(words) => {
            let size = shape.size.unwrap_or(TEXT_SIZE) * map.width_scale();
            Form::Text {
                words: words.clone(),
                at: map.apply(shape.at.unwrap_or([0.0, 0.0])),
                size,
                angle: map.angle(),
                align: shape.align.unwrap_or(Align::Center),
                valign: shape.valign.unwrap_or(Valign::Middle),
                background: color(shape.background.as_ref()),
            }
        }
        // Groups are walked by `ready_all`, and never come here.
        Geometry::Group(_) => Form::Path {
            lines: Vec::new(),
            area: None,
            heads: Vec::new(),
        },
    };
    let motion = ShapeMotion {
        joint: given.joint,
        shown: given.shown.clone(),
        opacity: given.opacities.clone(),
        fill: fill_source.tracked(),
        stroke: stroke.and(given.stroke.tracked()),
        width: stroke.and(
            given
                .stroke_width
                .tracked()
                .map(|at| (at, map.width_scale())),
        ),
        line: line_kept,
    };
    Ready {
        form,
        stroke,
        fill,
        opacity: given.opacity.clamp(0.0, 1.0) as f32,
        named: given.named.clone(),
        tip: given.tip.clone(),
        motion: (motion != ShapeMotion::default()).then(|| Box::new(motion)),
    }
}

/// A closed shape: its outline stroked closed, and its area filled.
fn closed(outline: Vec<Point>, area: Option<Area>) -> Form {
    Form::Path {
        lines: vec![(outline, true)],
        area,
        heads: Vec::new(),
    }
}

/// An open shape: its line, with the arrows' heads `arrow` asks for at its ends, drawn by `stroke`, the line drawn up
/// to each head's base; and the area a fill closes, when it has one. Both heads are made from the line as given, and
/// each takes at most the line's length, or half of it when both ends have one, so that two never cross ([`head`]).
fn open(
    mut line: Vec<Point>,
    area: Option<Area>,
    arrow: Option<Arrow>,
    stroke: Option<Stroke>,
) -> Form {
    let mut heads = Vec::new();
    if let (Some(arrow), Some(stroke)) = (arrow, stroke) {
        let (start, end) = match arrow {
            Arrow::Start => (true, false),
            Arrow::End => (false, true),
            Arrow::Both => (true, true),
        };
        let length: f64 = line.windows(2).map(|piece| apart(piece[0], piece[1])).sum();
        let room = if start && end { length / 2.0 } else { length };
        let at_end = end.then(|| head(&line, room, stroke.width)).flatten();
        let mut reversed = line.clone();
        reversed.reverse();
        let at_start = start.then(|| head(&reversed, room, stroke.width)).flatten();
        if let Some((tip, long)) = at_end {
            shorten(&mut line, long);
            heads.push(tip);
        }
        if let Some((tip, long)) = at_start {
            line.reverse();
            shorten(&mut line, long);
            line.reverse();
            heads.push(tip);
        }
    }
    Form::Path {
        lines: vec![(line, false)],
        area,
        heads,
    }
}

/// How far `a` is from `b`.
fn apart(a: Point, b: Point) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// The head of an arrow at the last point of `line`, drawn by a stroke `width` wide, with `room` along the line to
/// take: a triangle five widths long and four wide, pointing along the line's last piece that has a length, scaled
/// down, its width with it, where it is longer than its room; and how long it is, which the line is shortened by, so
/// that the line does not show past its tip. None for a line of no length, or no width.
fn head(line: &[Point], room: f64, width: f64) -> Option<([Point; 3], f64)> {
    let tip = *line.last()?;
    let back = line.iter().rev().find(|point| **point != tip)?;
    let (dx, dy) = (tip[0] - back[0], tip[1] - back[1]);
    let length = dx.hypot(dy);
    if length == 0.0 || width <= 0.0 || room <= 0.0 {
        return None;
    }
    let (ux, uy) = (dx / length, dy / length);
    let shrink = (room / (5.0 * width)).min(1.0);
    let long = 5.0 * width * shrink;
    let half = 2.0 * width * shrink;
    let base = [tip[0] - ux * long, tip[1] - uy * long];
    Some((
        [
            tip,
            [base[0] - uy * half, base[1] + ux * half],
            [base[0] + uy * half, base[1] - ux * half],
        ],
        long,
    ))
}

/// Shortens `line` by `by` along its pieces from its last point, dropping the points it passes; one point is always
/// left.
fn shorten(line: &mut Vec<Point>, mut by: f64) {
    while by > 0.0 && line.len() >= 2 {
        let count = line.len();
        let (a, b) = (line[count - 2], line[count - 1]);
        let piece = apart(a, b);
        if piece > by {
            let kept = (piece - by) / piece;
            line[count - 1] = [a[0] + (b[0] - a[0]) * kept, a[1] + (b[1] - a[1]) * kept];
            return;
        }
        by -= piece;
        line.pop();
    }
}

/// How many straight pieces an arc of radius `radius` sweeping `sweep` degrees is cut into, so that it strays at most
/// `flatness` from them: more for a larger arc, or a finer flatness, at least one a quarter turn, at most
/// [`MOST_PIECES`].
pub fn pieces(radius: f64, sweep: f64, flatness: f64) -> usize {
    let sweep = sweep.abs().to_radians();
    let least = (sweep / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
    let step = if flatness >= radius {
        std::f64::consts::PI
    } else {
        2.0 * (1.0 - flatness / radius).acos()
    };
    let wanted = if step > 0.0 {
        (sweep / step).ceil()
    } else {
        MOST_PIECES as f64
    };
    (wanted.max(least) as usize).min(MOST_PIECES)
}

/// The points of an arc round `centre` of radius `radius`, from `from` to `to` degrees clockwise from the x axis
/// (y down), both ends included, cut to `flatness`.
pub fn arc_points(centre: Point, radius: f64, from: f64, to: f64, flatness: f64) -> Vec<Point> {
    let count = pieces(radius, to - from, flatness);
    (0..=count)
        .map(|step| {
            let angle = (from + (to - from) * step as f64 / count as f64).to_radians();
            [
                centre[0] + radius * angle.cos(),
                centre[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// The area an arc's fill fills: the slice to `centre` from its `curve`, or with `inner`, the band between the curve
/// and the arc of that radius. A slice is the fan of triangles from its centre and a band the strip between its two
/// arcs, which cover it exactly, whatever its sweep; a slice of at most 180 degrees is convex.
fn arc_area(centre: Point, radius: f64, inner: Option<f64>, curve: &[Point], sweep: f64) -> Area {
    let count = curve.len() as u32;
    match inner {
        None => {
            let mut outline = vec![centre];
            outline.extend_from_slice(curve);
            let triangles = (1..count).map(|at| [0, at, at + 1]).collect();
            Area {
                outline,
                triangles,
                convex: sweep.abs() <= 180.0,
            }
        }
        Some(inner) => {
            // The inner arc at the outer one's angles, so that the strip pairs them.
            let ratio = inner / radius.max(f64::MIN_POSITIVE);
            let mut outline = curve.to_vec();
            outline.extend(curve.iter().rev().map(|point| {
                [
                    centre[0] + (point[0] - centre[0]) * ratio,
                    centre[1] + (point[1] - centre[1]) * ratio,
                ]
            }));
            let total = 2 * count;
            let mut triangles = Vec::with_capacity(2 * count as usize);
            for at in 0..count - 1 {
                // The outer point `at` is paired with the inner point `total - 1 - at`.
                let (outer, next) = (at, at + 1);
                let (inner_at, inner_next) = (total - 1 - at, total - 2 - at);
                triangles.push([outer, next, inner_next]);
                triangles.push([outer, inner_next, inner_at]);
            }
            Area {
                outline,
                triangles,
                convex: false,
            }
        }
    }
}

/// The outline of a rectangle at `x`, `y`, `w` by `h`, its corners rounded by `radius`, at most half its shorter side,
/// cut to `flatness`, clockwise from its top left.
fn rounded(x: f64, y: f64, w: f64, h: f64, radius: f64, flatness: f64) -> Vec<Point> {
    let radius = corner_radius(w, h, radius);
    if radius == 0.0 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    let mut outline = Vec::new();
    for (centre, from) in [
        ([x + w - radius, y + radius], -90.0),
        ([x + w - radius, y + h - radius], 0.0),
        ([x + radius, y + h - radius], 90.0),
        ([x + radius, y + radius], 180.0),
    ] {
        outline.extend(arc_points(centre, radius, from, from + 90.0, flatness));
    }
    outline
}

/// How many straight pieces a Bézier curve of `points`, quadratic of three or cubic of four, is cut into, so that it
/// strays at most `flatness` from them: at least one, at most [`MOST_PIECES`]. Points of another count, which a check
/// refuses, are drawn as they are given, one piece fewer than they are.
pub fn bezier_pieces(points: &[Point], flatness: f64) -> usize {
    let second =
        |a: Point, b: Point, c: Point| (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1]);
    let (bend, factor) = match points {
        [a, b, c] => (second(*a, *b, *c), 0.25),
        [a, b, c, d] => (second(*a, *b, *c).max(second(*b, *c, *d)), 0.75),
        _ => return points.len().saturating_sub(1),
    };
    ((bend * factor / flatness.max(f64::MIN_POSITIVE))
        .sqrt()
        .ceil() as usize)
        .clamp(1, MOST_PIECES)
}

/// The points of a Bézier curve, quadratic of three points or cubic of four, cut to `flatness` ([`bezier_pieces`]),
/// both ends included.
pub fn bezier(points: &[Point], flatness: f64) -> Vec<Point> {
    if !(3..=4).contains(&points.len()) {
        return points.to_vec();
    }
    let count = bezier_pieces(points, flatness);
    (0..=count)
        .map(|step| {
            let t = step as f64 / count as f64;
            let u = 1.0 - t;
            let weights: Vec<f64> = if points.len() == 3 {
                vec![u * u, 2.0 * u * t, t * t]
            } else {
                vec![u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t]
            };
            points
                .iter()
                .zip(&weights)
                .fold([0.0, 0.0], |sum, (point, weight)| {
                    [sum[0] + point[0] * weight, sum[1] + point[1] * weight]
                })
        })
        .collect()
}

/// A convex outline's area: the fan of triangles from its first point.
fn convex_area(outline: Vec<Point>) -> Area {
    let count = outline.len() as u32;
    let triangles = (1..count.saturating_sub(1))
        .map(|at| [0, at, at + 1])
        .collect();
    Area {
        outline,
        triangles,
        convex: true,
    }
}

/// The area within `outline`, closed: convex, as egui fills it, when every turn goes one way and it goes round once;
/// cut by ear clipping otherwise ([`ear_clip`]).
fn area_of(outline: Vec<Point>) -> Area {
    if is_convex(&outline) {
        return convex_area(outline);
    }
    let triangles = ear_clip(&outline);
    Area {
        outline,
        triangles,
        convex: false,
    }
}

/// Twice the signed area of the triangle `a`, `b`, `c`.
fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// The signed area of the closed outline `points`.
pub fn signed_area(points: &[Point]) -> f64 {
    let count = points.len();
    (0..count)
        .map(|at| {
            let (a, b) = (points[at], points[(at + 1) % count]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Whether the closed outline `points` is convex: every turn, past points given twice and points in a line, one way,
/// and the turns together one round.
fn is_convex(points: &[Point]) -> bool {
    let mut corners: Vec<Point> = Vec::with_capacity(points.len());
    for point in points {
        if corners.last() != Some(point) {
            corners.push(*point);
        }
    }
    while corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    let count = corners.len();
    if count < 3 {
        return false;
    }
    let (mut sign, mut turned) = (0.0_f64, 0.0_f64);
    for at in 0..count {
        let (a, b, c) = (
            corners[(at + count - 1) % count],
            corners[at],
            corners[(at + 1) % count],
        );
        let turn = cross(a, b, c);
        if turn != 0.0 {
            if sign != 0.0 && turn.signum() != sign {
                return false;
            }
            sign = turn.signum();
        }
        let (one, two) = (
            (b[1] - a[1]).atan2(b[0] - a[0]),
            (c[1] - b[1]).atan2(c[0] - b[0]),
        );
        let mut by = two - one;
        while by > std::f64::consts::PI {
            by -= std::f64::consts::TAU;
        }
        while by < -std::f64::consts::PI {
            by += std::f64::consts::TAU;
        }
        turned += by;
    }
    sign != 0.0 && turned.abs() < std::f64::consts::TAU + 1e-6
}

/// Whether `p` is inside the triangle `a`, `b`, `c`, or on its edge, of either winding.
fn in_triangle(p: Point, a: Point, b: Point, c: Point) -> bool {
    let (one, two, three) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    let below = one < 0.0 || two < 0.0 || three < 0.0;
    let above = one > 0.0 || two > 0.0 || three > 0.0;
    !(below && above)
}

/// The triangles that cover the simple polygon `points`, closed, three indices into it each, by ear clipping. A point
/// given twice in a row is one point, and a corner in a line with its neighbours is dropped with no triangle, so that
/// points in a line and points given twice cut nothing wrong. An ear is a corner that turns the polygon's way with
/// no other corner on or in its triangle but those at its own corners' places. Where none is left, as in an outline
/// that crosses itself, which a closed curve can, the first corner that turns the polygon's way is cut anyway, so that
/// it always ends.
pub fn ear_clip(points: &[Point]) -> Vec<[u32; 3]> {
    let mut left: Vec<usize> = Vec::with_capacity(points.len());
    for (at, point) in points.iter().enumerate() {
        if left.last().is_none_or(|last| points[*last] != *point) {
            left.push(at);
        }
    }
    while left.len() > 1 && points[left[0]] == points[*left.last().unwrap_or(&0)] {
        left.pop();
    }
    let mut triangles = Vec::with_capacity(points.len().saturating_sub(2));
    let way = signed_area(&left.iter().map(|at| points[*at]).collect::<Vec<_>>()).signum();
    if way == 0.0 {
        return triangles;
    }
    // The corner looked at next, and how many were looked at since the last cut.
    let (mut at, mut tried) = (0, 0);
    while left.len() > 3 {
        let count = left.len();
        at %= count;
        let corner = |index: usize| {
            let (before, here, after) = (
                left[(index + count - 1) % count],
                left[index],
                left[(index + 1) % count],
            );
            (
                [before, here, after],
                [points[before], points[here], points[after]],
            )
        };
        let ([before, here, after], [a, b, c]) = corner(at);
        let turn = cross(a, b, c);
        let ear = turn.signum() == way
            && left.iter().all(|other| {
                let p = points[*other];
                p == a || p == b || p == c || !in_triangle(p, a, b, c)
            });
        if turn == 0.0 {
            // In a line with its neighbours, or folded back on them: it covers nothing, and goes with no triangle.
        } else if ear {
            triangles.push([before as u32, here as u32, after as u32]);
        } else if tried < count {
            at += 1;
            tried += 1;
            continue;
        } else {
            // No ear in a whole round: cut the first corner that turns the polygon's way, or this one.
            at = (0..count)
                .map(|step| (at + step) % count)
                .find(|index| {
                    let (_, [a, b, c]) = corner(*index);
                    cross(a, b, c).signum() == way
                })
                .unwrap_or(at);
            let ([before, here, after], _) = corner(at);
            triangles.push([before as u32, here as u32, after as u32]);
        }
        left.remove(at);
        // The corner before the one cut has new neighbours: look at it again first.
        at = (at + left.len() - 1) % left.len();
        tried = 0;
    }
    if left.len() == 3 && cross(points[left[0]], points[left[1]], points[left[2]]) != 0.0 {
        triangles.push([left[0] as u32, left[1] as u32, left[2] as u32]);
    }
    triangles
}

/// The colour `color` names on the theme `visuals`, or the theme's text colour for none, at `opacity`.
fn paint_color(color: Option<Color>, visuals: &egui::Visuals, opacity: f32) -> egui::Color32 {
    let base = color.map_or_else(
        || visuals.text_color(),
        |color| shade(color, visuals.dark_mode),
    );
    base.gamma_multiply(opacity)
}

/// Where a pass drew a drawing's texts: each by its shape's place in the drawing's order, as four corners in its
/// units.
pub type Texts = Vec<(usize, [Point; 4])>;

/// What a pass drew of a drawing, for a click and the pointer to find it there: where its texts went ([`Texts`]),
/// the values its tracks gave, in its motion's order, and where each of its joints was.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub texts: Texts,
    values: Vec<Option<Moved>>,
    poses: Vec<Transform>,
}

/// The value at `at` of `values`.
fn value(values: &[Option<Moved>], at: u16) -> Option<Moved> {
    values.get(usize::from(at)).copied().flatten()
}

impl Ready {
    /// Whether a pass whose tracks give `values` draws it: while each `shown` a track moves of it and its groups
    /// gives true.
    fn shown(&self, values: &[Option<Moved>]) -> bool {
        self.motion.as_ref().is_none_or(|motion| {
            motion
                .shown
                .iter()
                .all(|at| value(values, *at).and_then(Moved::bool).unwrap_or(true))
        })
    }

    /// Its opacity in such a pass: its own, by each a track gives it and its groups, each held to 0 to 1.
    fn opacity_in(&self, values: &[Option<Moved>]) -> f32 {
        let Some(motion) = &self.motion else {
            return self.opacity;
        };
        motion.opacity.iter().fold(self.opacity, |opacity, at| {
            let by = value(values, *at).and_then(Moved::number).unwrap_or(1.0);
            opacity * by.clamp(0.0, 1.0) as f32
        })
    }

    /// Its stroke's width in such a pass, in its units: a track's when one moves it, at least 0.
    fn width_in(&self, values: &[Option<Moved>]) -> Option<f64> {
        let stroke = self.stroke?;
        Some(match self.motion.as_ref().and_then(|motion| motion.width) {
            Some((at, scale)) => value(values, at)
                .and_then(Moved::number)
                .map_or(stroke.width, |width| width.max(0.0) * scale),
            None => stroke.width,
        })
    }

    /// The colour of its fill in such a pass, on the theme `visuals`, at `opacity`. A fill a track gives that has no
    /// value in the pass is the theme's text colour, as a stroke's is: the colour it was made ready with is a stand-in.
    fn fill_in(
        &self,
        values: &[Option<Moved>],
        visuals: &egui::Visuals,
        opacity: f32,
    ) -> egui::Color32 {
        match self.motion.as_ref().and_then(|motion| motion.fill) {
            Some(at) => value(values, at)
                .and_then(|moved| moved.colour(visuals.dark_mode))
                .map_or_else(
                    || paint_color(None, visuals, opacity),
                    |colour| colour.gamma_multiply(opacity),
                ),
            None => paint_color(self.fill, visuals, opacity),
        }
    }

    /// The colour of its stroke in such a pass, as [`Ready::fill_in`] gives its fill's.
    fn stroke_in(
        &self,
        values: &[Option<Moved>],
        visuals: &egui::Visuals,
        opacity: f32,
    ) -> egui::Color32 {
        let tracked = self.motion.as_ref().and_then(|motion| motion.stroke);
        match tracked.and_then(|at| value(values, at)?.colour(visuals.dark_mode)) {
            Some(colour) => colour.gamma_multiply(opacity),
            None => paint_color(
                self.stroke.and_then(|stroke| stroke.color),
                visuals,
                opacity,
            ),
        }
    }

    /// Its lines and its arrows' heads made again for a stroke `width` wide, when a track moves its width and it has
    /// an arrow; none otherwise, when those it was made with hold.
    fn reshaped(&self, width: f64) -> Option<Form> {
        let (line, arrow) = self.motion.as_ref()?.line.as_ref()?;
        Some(open(
            line.clone(),
            None,
            Some(*arrow),
            Some(Stroke { color: None, width }),
        ))
    }

    /// The map from its units to the view's in a pass whose joints are at `poses`; none outside every joint.
    fn pose(&self, poses: &[Transform]) -> Option<Transform> {
        let joint = self.motion.as_ref()?.joint?;
        poses.get(usize::from(joint)).copied()
    }
}

/// A drawing as a pass drew it at its place: what a click on it and the pointer over it find there.
#[derive(Clone)]
pub struct Placed {
    /// Its place on the page.
    pub place: egui::Rect,
    /// Its view, `[x, y, w, h]` in its units.
    pub view: [f64; 4],
    /// The drawing, when it was there to draw, with what the pass drew of it ([`Frame`]).
    pub ready: Option<(Arc<ShownDrawing>, Frame)>,
}

impl Placed {
    /// How its view is fitted into its place.
    fn fit(&self) -> Fit {
        Fit::into_rect(self.view, self.place)
    }

    /// The spot `at` of the page in the drawing's units, each rounded to 0.001; none for a spot beside its place.
    pub fn units(&self, at: egui::Pos2) -> Option<Point> {
        let round = |value: f64| (value * 1000.0).round() / 1000.0;
        self.exact(at).map(|[x, y]| [round(x), round(y)])
    }

    /// The id of the topmost shape with an id, its own or its group's, under the spot `at` of the page: its fill, its
    /// stroke within [`HIT_POINTS`] of it, or its words.
    pub fn shape_at(&self, at: egui::Pos2) -> Option<Id> {
        let (drawing, frame) = self.ready.as_ref()?;
        let point = self.exact(at)?;
        let found = topmost(
            drawing,
            frame,
            point,
            HIT_POINTS / self.fit().scale(),
            |shape| shape.named.is_some(),
        )?;
        drawing.shapes[found].named.clone()
    }

    /// The tip of the topmost shape with one under the spot `at` of the page.
    pub fn tip_at(&self, at: egui::Pos2) -> Option<Arc<str>> {
        let (drawing, frame) = self.ready.as_ref()?;
        let point = self.exact(at)?;
        let found = topmost(
            drawing,
            frame,
            point,
            HIT_POINTS / self.fit().scale(),
            |shape| shape.tip.is_some(),
        )?;
        drawing.shapes[found].tip.clone()
    }

    /// The spot `at` in the drawing's units, not rounded; none beside its place.
    fn exact(&self, at: egui::Pos2) -> Option<Point> {
        let fit = self.fit();
        if !self.place.contains(at) || !self.place.is_positive() || fit.scale() <= 0.0 {
            return None;
        }
        Some(fit.in_units(at))
    }
}

/// The place in the drawing's order of the topmost shape that `wanted` takes and `point`, in the view's units, falls
/// on, as `frame` drew it: in a triangle of its fill, within half its stroke's width and `reach` of its line or in an
/// arrow's head, or in the four corners the frame gives its words. A path in a joint is looked for in the joint's
/// units, where the frame put the joint, and a text where the frame drew it, its corners in the view's units; one a
/// track hid is not found, nor one whose joint's scale shrinks it to nothing.
fn topmost(
    drawing: &ShownDrawing,
    frame: &Frame,
    point: Point,
    reach: f64,
    wanted: impl Fn(&Ready) -> bool,
) -> Option<usize> {
    let words: HashMap<usize, &[Point; 4]> = frame
        .texts
        .iter()
        .map(|(at, corners)| (*at, corners))
        .collect();
    let undone: Vec<Option<Transform>> = frame.poses.iter().map(|pose| pose.inverse()).collect();
    (0..drawing.shapes.len()).rev().find(|at| {
        let shape = &drawing.shapes[*at];
        if !wanted(shape) || !shape.shown(&frame.values) {
            return false;
        }
        let (local, reach) = match shape.motion.as_ref().and_then(|motion| motion.joint) {
            None => (point, reach),
            Some(joint) => {
                let Some(Some(undo)) = undone.get(usize::from(joint)) else {
                    return false;
                };
                let scale = frame.poses[usize::from(joint)].width_scale();
                (undo.apply(point), reach / scale.max(f64::MIN_POSITIVE))
            }
        };
        match &shape.form {
            Form::Text { .. } => words.get(at).is_some_and(|[a, b, c, d]| {
                in_triangle(point, *a, *b, *c) || in_triangle(point, *a, *c, *d)
            }),
            Form::Path { lines, area, heads } => {
                let filled = shape.fill.is_some()
                    && area.as_ref().is_some_and(|area| {
                        area.triangles.iter().any(|[a, b, c]| {
                            in_triangle(
                                local,
                                area.outline[*a as usize],
                                area.outline[*b as usize],
                                area.outline[*c as usize],
                            )
                        })
                    });
                let stroked = shape.width_in(&frame.values).is_some_and(|width| {
                    let reshaped = shape.reshaped(width);
                    let (lines, heads) = match &reshaped {
                        Some(Form::Path { lines, heads, .. }) => (lines, heads),
                        _ => (lines, heads),
                    };
                    let near = width / 2.0 + reach;
                    lines
                        .iter()
                        .any(|(points, closes)| near_line(points, *closes, local, near))
                        || heads.iter().any(|[a, b, c]| in_triangle(local, *a, *b, *c))
                });
                filled || stroked
            }
        }
    })
}

/// Whether `point` is within `near` of the line through `points`, closed when `closes`.
fn near_line(points: &[Point], closes: bool, point: Point, near: f64) -> bool {
    let count = points.len();
    if count == 1 {
        return (point[0] - points[0][0]).hypot(point[1] - points[0][1]) <= near;
    }
    let pieces = if closes {
        count
    } else {
        count.saturating_sub(1)
    };
    (0..pieces).any(|at| distance(point, points[at], points[(at + 1) % count]) <= near)
}

/// How far `p` is from the segment `a`-`b`.
fn distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// The points `points` on the page, each given twice in a row given once, and for a closed path the last not given
/// again as the first; none for fewer than `least` points apart, which epaint cannot draw a path of.
fn apart_on_page(points: Vec<egui::Pos2>, closes: bool, least: usize) -> Option<Vec<egui::Pos2>> {
    let mut kept: Vec<egui::Pos2> = Vec::with_capacity(points.len());
    for point in points {
        if !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        if kept.last() != Some(&point) {
            kept.push(point);
        }
    }
    if closes {
        while kept.len() > 1 && kept.first() == kept.last() {
            kept.pop();
        }
    }
    (kept.len() >= least).then_some(kept)
}

/// Paints `drawing` fitted into `place` ([`Fit`]), cut at its edges, in the theme of `ui`: each shape in its order,
/// its fill under its stroke, then its arrows' heads; a text in its fill, or the theme's text colour. A path of fewer
/// than two points apart on the page, a fill of fewer than three, and a text whose size on the page is not finite are
/// passed over. Gives back where each text was drawn, as four corners in the drawing's units, for a click and the
/// pointer to find it ([`Placed`]). `values` are the values the drawing's tracks give in the pass, in the order of
/// the motion it was made ready for ([`ShownDrawing::motion`]): each joint is placed by them, and each style a track
/// moves taken from them; a shape a track hides is passed over, as is a text its joint's scale shrinks to nothing,
/// which its least size on the page would otherwise leave as a speck. A drawing no track moves is painted with none.
pub fn paint(
    ui: &egui::Ui,
    drawing: &ShownDrawing,
    place: egui::Rect,
    values: &[Option<Moved>],
) -> Frame {
    let painter = ui.painter().with_clip_rect(place.intersect(ui.clip_rect()));
    let visuals = ui.visuals();
    let fit = Fit::into_rect(drawing.view, place);
    let scale = fit.scale();
    let mut frame = Frame {
        texts: Vec::new(),
        values: values.to_vec(),
        poses: drawing.poses(values),
    };
    if scale <= 0.0 || !scale.is_finite() {
        return frame;
    }
    let in_units = |at: egui::Pos2| fit.in_units(at);
    let hairline = 1.0 / ui.ctx().pixels_per_point();
    for (index, shape) in drawing.shapes.iter().enumerate() {
        if !shape.shown(values) {
            continue;
        }
        let pose = shape.pose(&frame.poses);
        let on_page = |point: Point| fit.on_page(pose.map_or(point, |pose| pose.apply(point)));
        let opacity = shape.opacity_in(values);
        let pose_scale = pose.map_or(1.0, Transform::width_scale);
        match &shape.form {
            Form::Path { lines, area, heads } => {
                if let (Some(_), Some(area)) = (shape.fill, area) {
                    let color = shape.fill_in(values, visuals, opacity);
                    let outline: Vec<egui::Pos2> =
                        area.outline.iter().map(|point| on_page(*point)).collect();
                    if area.convex {
                        if let Some(outline) = apart_on_page(outline, true, 3) {
                            painter.add(egui::epaint::PathShape::convex_polygon(
                                outline,
                                color,
                                egui::Stroke::NONE,
                            ));
                        }
                    } else if outline
                        .iter()
                        .all(|point| point.x.is_finite() && point.y.is_finite())
                    {
                        let mut mesh = egui::Mesh::default();
                        for point in &outline {
                            mesh.colored_vertex(*point, color);
                        }
                        for [a, b, c] in &area.triangles {
                            mesh.add_triangle(*a, *b, *c);
                        }
                        painter.add(egui::Shape::mesh(mesh));
                        if shape.stroke.is_none()
                            && let Some(outline) = apart_on_page(outline, true, 2)
                        {
                            painter.add(egui::epaint::PathShape::closed_line(
                                outline,
                                egui::Stroke::new(hairline, color),
                            ));
                        }
                    }
                }
                if let Some(width) = shape.width_in(values) {
                    let color = shape.stroke_in(values, visuals, opacity);
                    let reshaped = shape.reshaped(width);
                    let (lines, heads) = match &reshaped {
                        Some(Form::Path { lines, heads, .. }) => (lines, heads),
                        _ => (lines, heads),
                    };
                    let width = (width * pose_scale * scale) as f32;
                    for (points, closes) in lines.iter().filter(|_| width > 0.0) {
                        let Some(points) = apart_on_page(
                            points.iter().map(|point| on_page(*point)).collect(),
                            *closes,
                            2,
                        ) else {
                            continue;
                        };
                        let stroke = egui::Stroke::new(width, color);
                        painter.add(if *closes {
                            egui::epaint::PathShape::closed_line(points, stroke)
                        } else {
                            egui::epaint::PathShape::line(points, stroke)
                        });
                    }
                    for head in heads {
                        if let Some(head) = apart_on_page(
                            head.iter().map(|point| on_page(*point)).collect(),
                            true,
                            3,
                        ) {
                            painter.add(egui::epaint::PathShape::convex_polygon(
                                head,
                                color,
                                egui::Stroke::NONE,
                            ));
                        }
                    }
                }
            }
            Form::Text {
                words,
                at,
                size,
                angle,
                align,
                valign,
                background,
            } => {
                if pose_scale <= 0.0 {
                    continue;
                }
                let color = shape.fill_in(values, visuals, opacity);
                let points = (*size * pose_scale * scale) as f32;
                let anchor = on_page(*at);
                let angle = pose.map_or(*angle, |pose| pose.turned(*angle));
                if !points.is_finite() || !anchor.x.is_finite() || !anchor.y.is_finite() {
                    continue;
                }
                let points = points.clamp(TEXT_POINTS[0], TEXT_POINTS[1]);
                let points = (points * 2.0).round() / 2.0;
                let galley = painter.layout_no_wrap(
                    words.clone(),
                    egui::FontId::proportional(points),
                    color,
                );
                let size = galley.size();
                let across = match align {
                    Align::Left => 0.0,
                    Align::Center => size.x / 2.0,
                    Align::Right => size.x,
                };
                let down = match valign {
                    Valign::Top => 0.0,
                    Valign::Middle => size.y / 2.0,
                    Valign::Bottom => size.y,
                };
                let (sin, cos) = (angle as f32).sin_cos();
                let turn = |x: f32, y: f32| egui::vec2(x * cos - y * sin, x * sin + y * cos);
                let top_left = anchor - turn(across, down);
                // The patch, round the words as the galley measures them, turned with them round the same corner;
                // a click on it falls on the text, as one on the words does.
                let margin = match background {
                    Some(_) => PATCH_MARGIN * points,
                    None => 0.0,
                };
                let corners = [
                    top_left + turn(-margin, -margin),
                    top_left + turn(size.x + margin, -margin),
                    top_left + turn(size.x + margin, size.y + margin),
                    top_left + turn(-margin, size.y + margin),
                ];
                frame.texts.push((index, corners.map(in_units)));
                if let Some(background) = background {
                    let patch = egui::Rect::from_min_size(top_left, size).expand(margin);
                    painter.add(
                        egui::epaint::RectShape::filled(
                            patch,
                            margin,
                            paint_color(Some(*background), visuals, opacity),
                        )
                        .with_angle_and_pivot(angle as f32, top_left),
                    );
                }
                painter.add(
                    egui::epaint::TextShape::new(top_left, galley, color).with_angle(angle as f32),
                );
            }
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The drawing `wire`, read and checked as a put of it is.
    fn drawing(wire: Value) -> Drawing {
        let drawing: Drawing = serde_json::from_value(wire).unwrap();
        drawing.check().unwrap();
        drawing
    }

    /// The area the triangles `triangles` of `points` cover together.
    fn covered(points: &[Point], triangles: &[[u32; 3]]) -> f64 {
        triangles
            .iter()
            .map(|[a, b, c]| {
                cross(
                    points[*a as usize],
                    points[*b as usize],
                    points[*c as usize],
                )
                .abs()
                    / 2.0
            })
            .sum()
    }

    /// Whether `p` is inside the closed outline `points`, by the even-odd rule.
    fn inside(points: &[Point], p: Point) -> bool {
        let count = points.len();
        let mut odd = false;
        for at in 0..count {
            let (a, b) = (points[at], points[(at + count - 1) % count]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                odd = !odd;
            }
        }
        odd
    }

    /// Checks that `triangles` cover the polygon `points` exactly: their areas sum to its own, and each one's middle is
    /// inside it.
    fn covers_exactly(points: &[Point], triangles: &[[u32; 3]], what: &str) {
        let area = signed_area(points).abs();
        let sum = covered(points, triangles);
        assert!(
            (sum - area).abs() <= 1e-9 * area.max(1.0),
            "{what}: {sum} against {area}"
        );
        for [a, b, c] in triangles {
            let (a, b, c) = (
                points[*a as usize],
                points[*b as usize],
                points[*c as usize],
            );
            let middle = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
            assert!(
                inside(points, middle),
                "{what}: a triangle {a:?} {b:?} {c:?} outside it"
            );
        }
    }

    #[test]
    fn ear_clipping_covers_a_polygon_exactly_and_nothing_outside_it_with_points_in_a_line_and_given_twice()
     {
        let star: Vec<Point> = (0..10)
            .map(|at| {
                let angle = f64::from(at) * std::f64::consts::PI / 5.0;
                let radius = if at % 2 == 0 { 10.0 } else { 4.0 };
                [radius * angle.cos(), radius * angle.sin()]
            })
            .collect();
        let cases: Vec<(&str, Vec<Point>)> = vec![
            (
                "convex",
                vec![[0.0, 0.0], [4.0, 0.0], [5.0, 3.0], [2.0, 5.0], [-1.0, 3.0]],
            ),
            (
                "concave",
                vec![[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [3.0, 2.0], [0.0, 6.0]],
            ),
            (
                "an arrow's notch",
                vec![[0.0, 0.0], [4.0, 2.0], [0.0, 4.0], [1.0, 2.0]],
            ),
            ("a star", star),
            (
                "collinear",
                vec![
                    [0.0, 0.0],
                    [2.0, 0.0],
                    [4.0, 0.0],
                    [4.0, 2.0],
                    [4.0, 4.0],
                    [2.0, 2.0],
                    [0.0, 4.0],
                    [0.0, 2.0],
                ],
            ),
            (
                "repeated",
                vec![
                    [0.0, 0.0],
                    [0.0, 0.0],
                    [6.0, 0.0],
                    [6.0, 6.0],
                    [6.0, 6.0],
                    [3.0, 2.0],
                    [0.0, 6.0],
                    [0.0, 0.0],
                ],
            ),
            (
                "an L, the other way round",
                vec![
                    [0.0, 0.0],
                    [0.0, 6.0],
                    [6.0, 6.0],
                    [6.0, 4.0],
                    [2.0, 4.0],
                    [2.0, 0.0],
                ],
            ),
        ];
        for (what, points) in cases {
            let triangles = ear_clip(&points);
            covers_exactly(&points, &triangles, what);
            assert!(
                triangles.iter().all(|[a, b, c]| a != b && b != c && a != c),
                "{what}: a triangle of a point given twice"
            );
        }
    }

    #[test]
    fn a_band_and_a_slice_past_180_degrees_are_covered_exactly_and_a_slice_within_180_is_convex() {
        let flatness = 0.01;
        let curve = arc_points([0.0, 0.0], 10.0, 0.0, 270.0, flatness);
        let slice = arc_area([0.0, 0.0], 10.0, None, &curve, 270.0);
        assert!(!slice.convex);
        covers_exactly(&slice.outline, &slice.triangles, "a slice of 270 degrees");
        let band = arc_area([0.0, 0.0], 10.0, Some(6.0), &curve, 270.0);
        assert!(!band.convex);
        covers_exactly(&band.outline, &band.triangles, "a band of 270 degrees");
        // A band all the way round covers the ring.
        let ring = arc_points([0.0, 0.0], 10.0, 0.0, 360.0, flatness);
        let whole = arc_area([0.0, 0.0], 10.0, Some(6.0), &ring, 360.0);
        let outer = signed_area(&ring[..ring.len() - 1]).abs();
        let inner = outer * 0.36;
        assert!((covered(&whole.outline, &whole.triangles) - (outer - inner)).abs() < 1e-9 * outer);
        let quarter = arc_points([0.0, 0.0], 10.0, -45.0, 45.0, flatness);
        assert!(arc_area([0.0, 0.0], 10.0, None, &quarter, 90.0).convex);
    }

    #[test]
    fn a_curve_is_cut_finer_the_larger_it_is_drawn() {
        let count = |size: f64| {
            let shown = ShownDrawing::of(&drawing(json!({
                "view": [0, 0, 100, 100], "size": [size, size],
                "shapes": [{"circle": [50, 50, 40]}, {"curve": [[0, 0], [50, 100], [100, 0]]}]
            })));
            shown
                .shapes
                .iter()
                .map(|shape| match &shape.form {
                    Form::Path { lines, .. } => lines[0].0.len(),
                    _ => 0,
                })
                .collect::<Vec<_>>()
        };
        let (small, large) = (count(100.0), count(800.0));
        assert!(
            large[0] > small[0] && large[1] > small[1],
            "{small:?} and {large:?}"
        );
        assert!(pieces(40.0, 360.0, 0.25) > pieces(40.0, 360.0, 1.0));
        assert!(pieces(40.0, 90.0, 0.25) < pieces(40.0, 360.0, 0.25));
        assert_eq!(
            pieces(1.0, 360.0, 100.0),
            4,
            "at least one piece a quarter turn"
        );
        // At the drawn size, no piece of the circle strays from it by more than the flatness.
        let shown = ShownDrawing::of(&drawing(
            json!({"view": [0, 0, 100, 100], "shapes": [{"circle": [50, 50, 40]}]}),
        ));
        let Form::Path { lines, .. } = &shown.shapes[0].form else {
            panic!("a circle is a closed line");
        };
        let (points, true) = &lines[0] else {
            panic!("a circle's line closes");
        };
        for at in 0..points.len() {
            let (a, b) = (points[at], points[(at + 1) % points.len()]);
            let middle = [(a[0] + b[0]) / 2.0 - 50.0, (a[1] + b[1]) / 2.0 - 50.0];
            assert!(40.0 - middle[0].hypot(middle[1]) <= FLATNESS + 1e-9);
        }
    }

    #[test]
    fn a_groups_move_turn_and_scale_put_a_point_where_svg_does() {
        let close = |one: Point, other: Point| {
            (one[0] - other[0]).abs() < 1e-9 && (one[1] - other[1]).abs() < 1e-9
        };
        // translate(10, 20) rotate(90) scale(2): (1, 0) is scaled to (2, 0), turned to (0, 2), moved to (10, 22).
        let map = Transform::of_group(Some([10.0, 20.0]), Some(90.0), Some([2.0, 2.0]));
        assert!(
            close(map.apply([1.0, 0.0]), [10.0, 22.0]),
            "{:?}",
            map.apply([1.0, 0.0])
        );
        assert!(
            close(map.apply([0.0, 1.0]), [8.0, 20.0]),
            "{:?}",
            map.apply([0.0, 1.0])
        );
        // A group in a group: the outer map after the inner one.
        let inner = Transform::of_group(Some([1.0, 0.0]), None, Some([1.0, 3.0]));
        let both = map.then(inner);
        assert!(close(
            both.apply([0.0, 1.0]),
            map.apply(inner.apply([0.0, 1.0]))
        ));
        assert!(close(both.apply([0.0, 1.0]), [4.0, 22.0]));
        // A stroke widens by the geometric mean of a scale of two numbers, a text's size too.
        let shown = ShownDrawing::of(&drawing(json!({"view": [0, 0, 100, 100], "shapes": [
            {"group": [{"line": [0, 0, 1, 0], "stroke_width": 2}, {"text": "a", "at": [1, 1], "size": 10}],
             "scale": [2, 8], "turn": 30, "move": [5, 5]}
        ]})));
        assert_eq!(shown.shapes[0].stroke.unwrap().width, 2.0 * 4.0);
        let Form::Text {
            size, angle, at, ..
        } = &shown.shapes[1].form
        else {
            panic!("a text");
        };
        assert!((size - 40.0).abs() < 1e-9 && (angle.to_degrees() - 30.0).abs() < 1e-9);
        let expected =
            Transform::of_group(Some([5.0, 5.0]), Some(30.0), Some([2.0, 8.0])).apply([1.0, 1.0]);
        assert!(close(*at, expected));
    }

    #[test]
    fn what_a_shape_takes_from_its_groups_and_what_it_draws_with_neither_stroke_nor_fill() {
        let shown = ShownDrawing::of(&drawing(json!({"view": [0, 0, 100, 100], "shapes": [
            {"group": [
                {"group": [{"circle": [0, 0, 1], "opacity": 0.5}], "id": "inner", "opacity": 0.5},
                {"circle": [0, 0, 1], "fill": "red", "id": "own", "tip": "mine"}
            ], "id": "outer", "stroke": "blue", "stroke_width": 3, "fill": "green", "tip": "the group"},
            {"circle": [0, 0, 1]},
            {"text": "a", "at": [0, 0]}
        ]})));
        let first = &shown.shapes[0];
        assert_eq!(first.named.as_ref().map(Id::as_str), Some("inner"));
        assert_eq!(first.opacity, 0.25);
        assert_eq!(first.fill, Color::parse("green"));
        assert_eq!(
            first.stroke,
            Some(Stroke {
                color: Color::parse("blue"),
                width: 3.0
            })
        );
        assert_eq!(first.tip.as_deref(), Some("the group"));
        let second = &shown.shapes[1];
        assert_eq!(second.named.as_ref().map(Id::as_str), Some("own"));
        assert_eq!(
            (second.fill, second.tip.as_deref()),
            (Color::parse("red"), Some("mine"))
        );
        // Neither stroke nor fill: stroked in the theme's text colour, named by nothing.
        let bare = &shown.shapes[2];
        assert_eq!(
            (bare.fill, bare.stroke, bare.named.as_ref()),
            (
                None,
                Some(Stroke {
                    color: None,
                    width: 1.0
                }),
                None
            )
        );
        // A text has no stroke, and is drawn in its fill or the theme's text colour.
        assert_eq!((shown.shapes[3].stroke, shown.shapes[3].fill), (None, None));
    }

    /// The drawing `wire` as a pass draws it at `place` on a page of the dark theme, with where its texts went.
    fn drawn(wire: Value, place: egui::Rect) -> Placed {
        drawn_with(Arc::new(ShownDrawing::of(&drawing(wire))), place, &[])
    }

    /// The drawing `shown` as a pass whose tracks give `values` draws it at `place` on a page of the dark theme.
    fn drawn_with(shown: Arc<ShownDrawing>, place: egui::Rect, values: &[Option<Moved>]) -> Placed {
        let ctx = egui::Context::default();
        let mut frame = Frame::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..egui::RawInput::default()
            },
            |ui| frame = paint(ui, &shown, place, values),
        )
        .textures_delta
        .clear();
        Placed {
            place,
            view: shown.view,
            ready: Some((shown, frame)),
        }
    }

    #[test]
    fn a_click_names_the_topmost_shape_with_an_id_under_it_its_fill_its_stroke_or_its_words() {
        // 100 by 100 units drawn at 200 by 200 points from (10, 10): two points a unit.
        let place = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 200.0));
        let on_page = |x: f32, y: f32| egui::pos2(10.0 + 2.0 * x, 10.0 + 2.0 * y);
        let drawn = drawn(
            json!({"view": [0, 0, 100, 100], "shapes": [
                {"id": "under", "rect": [10, 10, 40, 40], "fill": "blue"},
                {"id": "over", "circle": [30, 30, 10], "fill": "red"},
                {"id": "line", "line": [60, 10, 90, 10], "stroke_width": 2},
                {"id": "words", "text": "Am", "at": [75, 50], "size": 10},
                {"group": [{"group": [{"rect": [-5, -2, 10, 4], "fill": "green"}], "turn": 90}], "move": [75, 80],
                 "id": "turned"},
                {"polyline": [[10, 90], [40, 90]], "stroke": "gray"}
            ]}),
            place,
        );
        let at = |x: f32, y: f32| {
            drawn
                .shape_at(on_page(x, y))
                .map(|id| id.as_str().to_owned())
        };
        assert_eq!(
            at(30.0, 30.0).as_deref(),
            Some("over"),
            "the topmost of two"
        );
        assert_eq!(at(15.0, 15.0).as_deref(), Some("under"));
        // The line is 2 units wide, one each side, and the press counts 3 points, 1.5 units, past that.
        assert_eq!(at(75.0, 12.4).as_deref(), Some("line"));
        assert_eq!(at(75.0, 13.0), None, "past the stroke's reach");
        assert_eq!(at(75.0, 50.0).as_deref(), Some("words"));
        // Turned a quarter: the rect stands 4 wide and 10 tall round (75, 80).
        assert_eq!(at(75.0, 84.0).as_deref(), Some("turned"));
        assert_eq!(at(79.0, 80.0), None, "where the rect lay before it turned");
        // A shape with no id in no group with one names nothing; nor does a spot of nothing, or one beside the place.
        assert_eq!(at(25.0, 90.0), None);
        assert_eq!(at(60.0, 70.0), None);
        assert_eq!(drawn.shape_at(egui::pos2(5.0, 5.0)), None);
        assert_eq!(drawn.units(on_page(12.3456, 7.0)), Some([12.346, 7.0]));
        assert_eq!(drawn.units(egui::pos2(300.0, 5.0)), None);
    }

    #[test]
    fn the_pointer_over_a_shape_finds_its_tip_or_its_groups() {
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let drawn = drawn(
            json!({"view": [0, 0, 100, 100], "shapes": [
                {"group": [{"circle": [20, 20, 10], "fill": "red"}], "tip": "the root"},
                {"circle": [60, 60, 10], "fill": "blue", "tip": "the fifth"},
                {"circle": [60, 60, 4], "fill": "teal"}
            ]}),
            place,
        );
        assert_eq!(
            drawn.tip_at(egui::pos2(20.0, 20.0)).as_deref(),
            Some("the root")
        );
        // The teal dot has no tip: the blue one's under it shows.
        assert_eq!(
            drawn.tip_at(egui::pos2(60.0, 60.0)).as_deref(),
            Some("the fifth")
        );
        assert_eq!(drawn.tip_at(egui::pos2(90.0, 10.0)), None);
    }

    /// The points of each line the shape at `at` of `shown` strokes.
    fn lines_of(shown: &ShownDrawing, at: usize) -> Vec<(Vec<Point>, bool)> {
        match &shown.shapes[at].form {
            Form::Path { lines, .. } => lines.clone(),
            Form::Text { .. } => panic!("a text has no lines"),
        }
    }

    #[test]
    fn a_drawing_is_made_ready_for_its_size_held_to_the_display_side_as_an_image_is() {
        assert_eq!(
            drawn_size([0.0, 0.0, 100.0, 130.0], Some([200.0, 260.0])),
            [200.0, 260.0]
        );
        assert_eq!(drawn_size([0.0, 0.0, 1e6, 5e5], None), [2048.0, 1024.0]);
        assert_eq!(
            drawn_size([0.0, 0.0, 1.0, 1.0], Some([1024.0, 8192.0])),
            [256.0, 2048.0]
        );
        // A circle in a view a million wide is cut for 2,048 points, not a million.
        let shown = ShownDrawing::of(&drawing(json!({
            "view": [0, 0, 1_000_000, 1_000_000], "shapes": [{"circle": [500_000, 500_000, 400_000]}]
        })));
        let flatness = FLATNESS / (2048.0 / 1e6);
        assert_eq!(
            lines_of(&shown, 0)[0].0.len(),
            pieces(400_000.0, 360.0, flatness)
        );
    }

    #[test]
    fn ten_thousand_large_circles_are_made_ready_within_the_budget_in_well_under_a_second() {
        let circles: Vec<Value> = (0..10_000)
            .map(|at| json!({"circle": [500_000 + at, 500_000, 400_000]}))
            .collect();
        let read = drawing(json!({"view": [0, 0, 1_000_000, 1_000_000], "shapes": circles}));
        let fine = FLATNESS / (2048.0 / 1e6);
        assert!(
            drawn_points(&read.shapes, Transform::IDENTITY, fine, &|_| None) > MOST_DRAWN_POINTS,
            "the drawing is past the budget at the finest flatness"
        );

        let started = std::time::Instant::now();
        let shown = ShownDrawing::of(&read);
        let took = started.elapsed();

        let drawn: usize = (0..shown.shapes.len())
            .map(|at| {
                lines_of(&shown, at)
                    .iter()
                    .map(|(points, _)| points.len())
                    .sum::<usize>()
            })
            .sum();
        assert_eq!(shown.shapes.len(), 10_000);
        assert!(drawn <= MOST_DRAWN_POINTS, "{drawn} points drawn");
        assert!(
            drawn > MOST_DRAWN_POINTS / 8,
            "{drawn} points: coarser than it needs to be"
        );
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
    }

    #[test]
    fn the_count_of_drawn_points_is_the_number_the_cut_makes() {
        let read = drawing(json!({"view": [0, 0, 100, 100], "shapes": [
            {"group": [
                {"circle": [0, 0, 30]},
                {"rect": [0, 0, 40, 20], "radius": 6},
                {"arc": [0, 0, 30, 10, 250], "inner": 12, "fill": "red"},
                {"arc": [0, 0, 30, -30, 300], "fill": "red"},
                {"curve": [[0, 0], [30, 90], [60, -40], [90, 10]]},
                {"polyline": [[0, 0], [5, 5], [9, 0]]},
                {"line": [0, 0, 1, 1]}
            ], "scale": [3, 0.5], "turn": 20}
        ]}));
        for flatness in [0.01, 0.25, 4.0] {
            let (slots, motion) = (HashMap::new(), Motion::default());
            let mut made = Making {
                slots: &slots,
                motion: &motion,
                flatness,
                shapes: Vec::new(),
                joints: Vec::new(),
            };
            made.all(&read.shapes, &Inherited::top());
            let shapes = made.shapes;
            let made: usize = shapes
                .iter()
                .map(|shape| match &shape.form {
                    // A filled arc is counted by its area's outline, which its lines are cut from.
                    Form::Path { lines, area, .. } => area.as_ref().map_or_else(
                        || lines.iter().map(|(points, _)| points.len()).sum(),
                        |area| area.outline.len(),
                    ),
                    Form::Text { .. } => 1,
                })
                .sum::<usize>()
                // The circle's line leaves out its last point, which is its first.
                + 1;
            assert_eq!(
                drawn_points(&read.shapes, Transform::IDENTITY, flatness, &|_| None),
                made,
                "at {flatness}"
            );
        }
    }

    #[test]
    fn a_full_circle_slice_and_a_full_band_stroke_their_curves_and_never_the_centre() {
        let shown = ShownDrawing::of(&drawing(json!({"view": [-50, -50, 100, 100], "shapes": [
            {"arc": [0, 0, 40, 0, 360], "fill": "blue", "stroke": "gray", "id": "slice"},
            {"arc": [0, 0, 40, 90, -270], "inner": 25, "fill": "blue", "stroke": "gray"}
        ]})));
        let radius = |point: &Point| point[0].hypot(point[1]);
        let slice = lines_of(&shown, 0);
        assert_eq!(slice.len(), 1, "one circle");
        assert!(slice[0].1, "closed");
        assert!(
            slice[0]
                .0
                .iter()
                .all(|point| (radius(point) - 40.0).abs() < 1e-9),
            "a point off the curve: {:?}",
            slice[0].0
        );
        let band = lines_of(&shown, 1);
        assert_eq!(band.len(), 2, "two circles");
        for ((points, closes), expected) in band.iter().zip([40.0, 25.0]) {
            assert!(*closes);
            assert!(
                points
                    .iter()
                    .all(|point| (radius(point) - expected).abs() < 1e-9)
            );
        }
        // The seam is not drawn twice: no point given again as the first.
        assert_ne!(slice[0].0.first(), slice[0].0.last());
        // A press at the slice's centre finds its fill, and one just past its curve its stroke.
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let drawn = drawn(
            json!({"view": [-50, -50, 100, 100], "shapes": [
                {"arc": [0, 0, 40, 0, 360], "stroke": "gray", "id": "ring"}
            ]}),
            place,
        );
        assert_eq!(
            drawn.shape_at(egui::pos2(50.0, 50.0)),
            None,
            "a stroke alone: no centre"
        );
        assert_eq!(
            drawn
                .shape_at(egui::pos2(91.0, 50.0))
                .as_ref()
                .map(Id::as_str),
            Some("ring")
        );
    }

    #[test]
    fn a_line_in_a_filled_group_is_stroked_in_the_text_colour_and_not_filled() {
        let shown = ShownDrawing::of(&drawing(json!({"view": [0, 0, 100, 100], "shapes": [
            {"group": [
                {"line": [0, 0, 10, 10]},
                {"polyline": [[0, 0], [5, 9], [10, 0]], "fill": "red"},
                {"circle": [5, 5, 2]}
            ], "fill": "green"}
        ]})));
        let text_coloured = Some(Stroke {
            color: None,
            width: 1.0,
        });
        for at in [0, 1] {
            assert_eq!(
                (shown.shapes[at].stroke, shown.shapes[at].fill),
                (text_coloured, None),
                "shape {at}"
            );
            let Form::Path { area, .. } = &shown.shapes[at].form else {
                panic!("a path");
            };
            assert_eq!(area, &None);
        }
        // A circle in the group is filled, with no stroke of its own.
        assert_eq!(
            (shown.shapes[2].stroke, shown.shapes[2].fill),
            (None, Color::parse("green"))
        );
    }

    #[test]
    fn a_view_of_another_shape_than_its_size_is_fitted_and_centred_as_svg_does() {
        // View 100 by 100 in a place 200 by 100 from (10, 10): one point a unit, the view centred across.
        let place = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 100.0));
        let fit = Fit::into_rect([0.0, 0.0, 100.0, 100.0], place);
        assert_eq!(fit.scale(), 1.0);
        assert_eq!(fit.on_page([50.0, 50.0]), place.center());
        assert_eq!(fit.on_page([0.0, 0.0]), egui::pos2(60.0, 10.0));
        assert_eq!(fit.on_page([100.0, 100.0]), egui::pos2(160.0, 110.0));
        let drawn = drawn(
            json!({"view": [0, 0, 100, 100], "size": [200, 100], "shapes": [
                {"circle": [50, 50, 5], "fill": "red", "id": "middle"},
                {"rect": [0, 90, 100, 10], "fill": "blue", "id": "bottom"}
            ]}),
            place,
        );
        assert_eq!(drawn.units(place.center()), Some([50.0, 50.0]));
        assert_eq!(
            drawn.shape_at(place.center()).as_ref().map(Id::as_str),
            Some("middle")
        );
        // The bottom of the view is drawn at the bottom of the place, not cut off below it.
        assert_eq!(
            drawn
                .shape_at(egui::pos2(110.0, 105.0))
                .as_ref()
                .map(Id::as_str),
            Some("bottom")
        );
        // Beside the view, in the place's margin, a spot is past the view's edge.
        assert_eq!(drawn.units(egui::pos2(35.0, 60.0)), Some([-25.0, 50.0]));
        // Made ready for the scale of the fit, the smaller of the two.
        let tall = ShownDrawing::of(&drawing(json!({
            "view": [0, 0, 100, 100], "size": [800, 100], "shapes": [{"circle": [50, 50, 40]}]
        })));
        assert_eq!(lines_of(&tall, 0)[0].0.len(), pieces(40.0, 360.0, FLATNESS));
    }

    #[test]
    fn arrows_at_both_ends_of_a_short_line_draw_two_heads_that_do_not_cross() {
        let shown = ShownDrawing::of(&drawing(json!({"view": [0, 0, 100, 100], "shapes": [
            {"line": [0, 0, 15, 0], "stroke_width": 4, "arrow": "both"},
            {"polyline": [[0, 50], [60, 50], [60, 80]], "stroke_width": 2, "arrow": "both"}
        ]})));
        let Form::Path { heads, lines, .. } = &shown.shapes[0].form else {
            panic!("a path");
        };
        assert_eq!(heads.len(), 2);
        let tips: Vec<Point> = heads.iter().map(|head| head[0]).collect();
        assert!(
            tips.contains(&[15.0, 0.0]) && tips.contains(&[0.0, 0.0]),
            "{tips:?}"
        );
        for head in heads {
            let (low, high) = if head[0] == [15.0, 0.0] {
                (7.5, 15.0)
            } else {
                (0.0, 7.5)
            };
            for point in head {
                assert!(
                    point[0] >= low - 1e-9 && point[0] <= high + 1e-9,
                    "{head:?} past its half"
                );
            }
            // Scaled down to its room, its width with it: 7.5 long, 6 wide.
            let width = (head[1][1] - head[2][1]).abs();
            assert!((width - 6.0).abs() < 1e-9, "{head:?}");
        }
        // The line is drawn up to the heads' bases, which meet in its middle.
        assert!(lines[0].0.iter().all(|point| (point[0] - 7.5).abs() < 1e-9));
        // A long polyline keeps heads of their full size, 10 long, and is drawn between their bases.
        let Form::Path { heads, lines, .. } = &shown.shapes[1].form else {
            panic!("a path");
        };
        assert_eq!(heads.len(), 2);
        let near = |one: &Point, other: Point| apart(*one, other) < 1e-9;
        assert!(near(&lines[0].0[0], [10.0, 50.0]), "{:?}", lines[0].0);
        assert!(near(&lines[0].0[1], [60.0, 50.0]), "{:?}", lines[0].0);
        assert!(near(&lines[0].0[2], [60.0, 70.0]), "{:?}", lines[0].0);
    }

    #[test]
    fn shapes_of_no_size_are_painted_with_nothing_epaint_cannot_draw() {
        let shown = Arc::new(ShownDrawing::of(&drawing(json!({
            "view": [0, 0, 100, 100], "shapes": [
                {"circle": [5, 5, 0], "fill": "red", "stroke": "blue"},
                {"rect": [10, 10, 0, 0], "radius": 3, "fill": "red"},
                {"line": [20, 20, 20, 20], "arrow": "both"},
                {"arc": [30, 30, 0, 0, 360], "fill": "red", "stroke": "gray"},
                {"polygon": [[40, 40], [41, 40], [40, 41]], "fill": "red"},
                {"text": "a", "at": [50, 50]}
            ]
        }))));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..egui::RawInput::default()
            },
            |ui| {
                paint(
                    ui,
                    &shown,
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0)),
                    &[],
                );
            },
        );
        output.textures_delta.clear();
        let meshes = ctx.tessellate(output.shapes, output.pixels_per_point);
        let mut vertices = 0;
        for primitive in meshes {
            if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                vertices += mesh.vertices.len();
                assert!(
                    mesh.vertices
                        .iter()
                        .all(|vertex| vertex.pos.x.is_finite() && vertex.pos.y.is_finite()),
                    "a vertex that is not finite"
                );
            }
        }
        assert!(vertices > 0, "the polygon and the text are drawn");
    }

    #[test]
    fn a_texts_background_is_a_rounded_patch_round_its_words_as_measured_wide_letters_too_and_takes_a_click()
     {
        // Twenty W's, the widest letters, which no estimate of a width per character held: drawn at 16 points, the
        // second turned a quarter round its point.
        let words = "W".repeat(20);
        let wire = json!({"view": [0, 0, 600, 200], "shapes": [
            {"id": "label", "text": words, "at": [20, 40], "size": 16, "align": "left", "background": "#101010",
             "fill": "#ffffff", "opacity": 0.8},
            {"group": [{"text": "WW", "at": [0, 0], "background": "#101010"}], "move": [300, 150], "turn": 90},
            {"text": "plain", "at": [500, 40]}
        ]});
        let shown = Arc::new(ShownDrawing::of(&drawing(wire.clone())));
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..egui::RawInput::default()
            },
            |ui| {
                paint(ui, &shown, place, &[]);
            },
        );
        output.textures_delta.clear();
        let shapes: Vec<egui::Shape> = output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect();
        let patches: Vec<&egui::epaint::RectShape> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        let texts: Vec<&egui::epaint::TextShape> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            patches.len(),
            2,
            "a patch for each text with a background, none for the plain one"
        );
        assert_eq!(texts.len(), 3);
        // Each patch is drawn before its words, under them.
        let first_patch = shapes
            .iter()
            .position(|shape| matches!(shape, egui::Shape::Rect(_)));
        let first_text = shapes
            .iter()
            .position(|shape| matches!(shape, egui::Shape::Text(_)));
        assert!(first_patch < first_text);

        let (patch, text) = (patches[0], texts[0]);
        // The words as egui laid them out, a line's height, and the ink of their glyphs inside it.
        let words_rect = egui::Rect::from_min_size(text.pos, text.galley.size());
        assert!(words_rect.contains_rect(text.visual_bounding_rect()));
        let margin = PATCH_MARGIN * 16.0;
        assert!(
            words_rect.width() > 20.0 * 16.0 * 0.62 + 50.0,
            "wide letters: {words_rect:?}"
        );
        assert!(
            patch.rect.contains_rect(words_rect),
            "the patch {:?} holds the words {words_rect:?}",
            patch.rect
        );
        for (patch_side, words_side) in [
            (patch.rect.left(), words_rect.left() - margin),
            (patch.rect.right(), words_rect.right() + margin),
            (patch.rect.top(), words_rect.top() - margin),
            (patch.rect.bottom(), words_rect.bottom() + margin),
        ] {
            assert!(
                (patch_side - words_side).abs() < 1.0,
                "{patch:?} round {words_rect:?}"
            );
        }
        assert!(patch.corner_radius.nw > 0, "rounded corners");
        // In the colour given, at the shape's opacity, as its words are.
        assert_eq!(
            patch.fill,
            egui::Color32::from_rgb(16, 16, 16).gamma_multiply(0.8)
        );
        // The turned one turns with its words, round the same corner.
        assert_eq!(patches[1].angle, texts[1].angle);
        assert!((patches[1].angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);

        // A click on the patch, past the words, names the text, and one past the patch nothing.
        let drawn = drawn(wire, place);
        let left = words_rect.left();
        let middle = words_rect.center().y;
        assert_eq!(
            drawn
                .shape_at(egui::pos2(left - margin / 2.0, middle))
                .map(|id| id.as_str().to_owned())
                .as_deref(),
            Some("label")
        );
        assert_eq!(
            drawn.shape_at(egui::pos2(left - margin - 2.0, middle)),
            None
        );
    }

    /// The tracks `wire`, as a document gives them.
    fn tracks(wire: Value) -> Vec<Track> {
        serde_json::from_value(wire).unwrap()
    }

    /// What `tracks` give at `position`, in the order of `motion`, as a pass works them out.
    fn values_at(tracks: &[Track], motion: &Motion, position: f64) -> Vec<Option<Moved>> {
        motion
            .0
            .iter()
            .map(|slot| {
                let track = tracks.iter().find(|track| {
                    track.shape.as_ref() == Some(&slot.shape)
                        && Moves::of(&track.property) == Some(slot.moves)
                })?;
                Moved::of(track.sample(position)?)
            })
            .collect()
    }

    #[test]
    fn a_group_a_track_moves_is_made_ready_once_in_its_own_units_and_drawn_and_clicked_where_its_value_puts_it()
     {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "head", "move": [10, 0], "group": [{"rect": [-5, 0, 10, 100], "fill": "red"}]},
            {"id": "still", "rect": [90, 0, 10, 10], "fill": "blue"}
        ]});
        let moving = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "head", "property": "move",
             "keys": [[0, [0, 0]], [4, [80, 0]]]}
        ]));
        let motion = Motion::of(&moving).unwrap();
        let shown = Arc::new(ShownDrawing::moved_by(&drawing(wire), &motion));
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));

        // One joint, the group, whose rect is kept in its own units, round its 0; the other shape as it was.
        assert_eq!(shown.joints.len(), 1);
        let Form::Path { lines, .. } = &shown.shapes[0].form else {
            panic!("a rect");
        };
        let xs: Vec<f64> = lines[0].0.iter().map(|[x, _]| *x).collect();
        assert_eq!(
            (
                xs.iter().copied().fold(f64::MAX, f64::min),
                xs.iter().copied().fold(f64::MIN, f64::max)
            ),
            (-5.0, 5.0)
        );
        assert!(shown.shapes[1].motion.is_none());
        for (position, at) in [
            (0.0, 0.0),
            (1.0, 20.0),
            (2.0, 40.0),
            (4.0, 80.0),
            (9.0, 80.0),
        ] {
            let values = values_at(&moving, &motion, position);
            let placed = drawn_with(Arc::clone(&shown), place, &values);
            assert_eq!(
                placed
                    .shape_at(egui::pos2(at as f32, 50.0))
                    .as_ref()
                    .map(Id::as_str),
                Some("head"),
                "at beat {position} the head is at {at}"
            );
            // Where the group's own move put it, the track's value stands in its place.
            if at != 10.0 {
                assert_ne!(
                    placed
                        .shape_at(egui::pos2(10.0, 50.0))
                        .as_ref()
                        .map(Id::as_str),
                    Some("head"),
                    "at beat {position}"
                );
            }
            assert_eq!(
                placed
                    .shape_at(egui::pos2(95.0, 5.0))
                    .as_ref()
                    .map(Id::as_str),
                Some("still")
            );
        }
    }

    #[test]
    fn a_text_in_a_group_a_track_moves_is_clicked_and_tipped_where_it_is_drawn_and_not_elsewhere() {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "label", "tip": "the word", "group": [{"text": "now", "at": [0, 50], "size": 10}]}
        ]});
        let moving = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "label", "property": "move",
             "keys": [[0, [0, 0]], [4, [80, 0]]]}
        ]));
        let motion = Motion::of(&moving).unwrap();
        let shown = Arc::new(ShownDrawing::moved_by(&drawing(wire), &motion));
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let named = |placed: &Placed, x: f32| {
            placed
                .shape_at(egui::pos2(x, 50.0))
                .map(|id| id.as_str().to_owned())
        };
        for (position, at) in [(0.0, 0.0), (2.0, 40.0), (4.0, 80.0)] {
            let placed = drawn_with(
                Arc::clone(&shown),
                place,
                &values_at(&moving, &motion, position),
            );
            assert_eq!(
                named(&placed, at).as_deref(),
                Some("label"),
                "at beat {position} the word is drawn round {at}"
            );
            assert_eq!(
                placed.tip_at(egui::pos2(at, 50.0)).as_deref(),
                Some("the word")
            );
            // Not where it stood before the track moved it, nor as far again past where it is.
            for elsewhere in [0.0, 2.0 * at] {
                if elsewhere != at {
                    assert_eq!(
                        named(&placed, elsewhere),
                        None,
                        "at beat {position}, {elsewhere}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_text_its_joint_scales_to_nothing_is_neither_drawn_nor_found() {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "pop", "move": [50, 50], "group": [{"text": "now", "at": [0, 0], "size": 10}]}
        ]});
        let growing = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "pop", "property": "scale", "keys": [[0, 0], [1, 1]]}
        ]));
        let motion = Motion::of(&growing).unwrap();
        let shown = Arc::new(ShownDrawing::moved_by(&drawing(wire), &motion));
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        for (position, drawn) in [(0.0, false), (0.5, true), (1.0, true)] {
            let placed = drawn_with(
                Arc::clone(&shown),
                place,
                &values_at(&growing, &motion, position),
            );
            let Some((_, frame)) = placed.ready.as_ref() else {
                panic!("drawn");
            };
            assert_eq!(frame.texts.len(), usize::from(drawn), "at beat {position}");
            assert_eq!(
                placed.shape_at(egui::pos2(50.0, 50.0)).is_some(),
                drawn,
                "at beat {position}"
            );
        }
    }

    #[test]
    fn a_scale_key_past_the_most_cut_scale_cuts_its_group_for_that_and_leaves_the_other_curves_as_they_were()
     {
        // A still circle first, then a group of 150 rings that a track may scale a long way.
        let rings: Vec<Value> = (0..150)
            .map(|at| json!({"circle": [at % 15 * 6, at / 15 * 6, 2]}))
            .collect();
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"circle": [50, 50, 40], "stroke": "blue"},
            {"id": "zoom", "group": rings}
        ]});
        let made = |keys: Option<Value>| {
            let motion = keys.map_or_else(Motion::default, |keys| {
                Motion::of(&tracks(json!([
                    {"clock": "song", "item": "bars", "shape": "zoom", "property": "scale", "keys": keys}
                ])))
                .unwrap()
            });
            let shown = ShownDrawing::moved_by(&drawing(wire.clone()), &motion);
            (
                motion,
                lines_of(&shown, 0)[0].0.len(),
                lines_of(&shown, 1)[0].0.len(),
            )
        };
        let (_, still, ring) = made(None);
        let (capped, still_capped, ring_capped) = made(Some(json!([[0, 1], [4, MOST_CUT_SCALE]])));
        let (far, still_far, ring_far) = made(Some(json!([[0, 1], [4, 100_000]])));
        assert_eq!(far.0[0].reach, MOST_CUT_SCALE.to_bits());
        assert_eq!(
            far, capped,
            "a key past it makes the drawing ready as one at it"
        );
        assert_eq!((still_far, ring_far), (still_capped, ring_capped));
        assert_eq!(
            still_far, still,
            "the still circle is cut as without the track"
        );
        assert!(
            ring_far > 4 * ring,
            "{ring_far} points a ring cut for {MOST_CUT_SCALE} times, {ring} at 1"
        );
    }

    #[test]
    fn a_fill_a_track_gives_is_the_themes_text_colour_in_a_pass_that_has_no_value_for_it() {
        let fill = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "dot", "property": "fill",
             "keys": [[0, "#ff0000"], [2, "#0000ff"]]}
        ]));
        let motion = Motion::of(&fill).unwrap();
        let shown = ShownDrawing::moved_by(
            &drawing(json!({"view": [0, 0, 100, 100], "shapes": [
                {"id": "dot", "circle": [50, 50, 20], "fill": "green"}
            ]})),
            &motion,
        );
        let dot = &shown.shapes[0];
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            assert_eq!(dot.fill_in(&[None], &visuals, 1.0), visuals.text_color());
            assert_eq!(
                dot.fill_in(&values_at(&fill, &motion, 0.0), &visuals, 1.0),
                shade(Color::Rgb([255, 0, 0]), visuals.dark_mode)
            );
        }
    }

    #[test]
    fn a_colour_track_goes_from_key_to_key_in_linear_light_after_each_is_shaded_for_the_theme() {
        let (red, blue) = (Color::Rgb([255, 0, 0]), Color::Rgb([0, 0, 255]));
        let half = Moved::Colour(red, blue, 0.5).colour(true).unwrap();
        let mid = egui::ecolor::gamma_u8_from_linear_f32(0.5);
        assert_eq!(half, egui::Color32::from_rgb(mid, 0, mid));
        assert!(
            mid > 180,
            "brighter than the sRGB numbers' half, 128: {mid}"
        );
        assert_eq!(
            Moved::Colour(red, blue, 0.0).colour(true),
            Some(shade(red, true))
        );
        assert_eq!(
            Moved::Colour(red, blue, 1.0).colour(false),
            Some(shade(blue, false))
        );
        // A named colour is shaded for each theme before the two are mixed.
        let named = Color::parse("green").unwrap();
        for dark in [true, false] {
            assert_eq!(
                Moved::Colour(named, named, 0.5).colour(dark),
                Some(shade(named, dark))
            );
        }
        // From the tracks' keys, as a pass samples them.
        let fill = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "dot", "property": "fill",
             "keys": [[0, "#ff0000"], [2, "#0000ff"]]}
        ]));
        assert_eq!(
            Moved::of(fill[0].sample(1.0).unwrap())
                .unwrap()
                .colour(true),
            Some(half)
        );
    }

    #[test]
    fn a_group_a_track_scales_has_its_curves_cut_for_the_largest_scale_its_keys_reach() {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "ring", "group": [{"circle": [0, 0, 10]}]}
        ]});
        let points = |keys: Value| {
            let scaling = tracks(json!([
                {"clock": "song", "item": "bars", "shape": "ring", "property": "scale", "keys": keys}
            ]));
            let shown =
                ShownDrawing::moved_by(&drawing(wire.clone()), &Motion::of(&scaling).unwrap());
            let Form::Path { lines, .. } = &shown.shapes[0].form else {
                panic!("a circle");
            };
            lines[0].0.len()
        };
        let (small, large) = (
            points(json!([[0, 1], [4, 1]])),
            points(json!([[0, 1], [4, [8, 2]]])),
        );
        assert!(
            large > 2 * small,
            "{small} points at a scale of 1, {large} at 8"
        );
    }

    #[test]
    fn a_shape_a_track_hides_is_neither_drawn_nor_found_and_opacities_multiply_down_its_groups() {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "group", "opacity": 0.5, "group": [
                {"id": "dot", "circle": [50, 50, 20], "fill": "red", "opacity": 0.8}
            ]}
        ]});
        let moving = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "dot", "property": "shown", "keys": [[0, true], [2, false]]},
            {"clock": "song", "item": "bars", "shape": "group", "property": "opacity",
             "keys": [[0, 1], [2, 0.25]]}
        ]));
        let motion = Motion::of(&moving).unwrap();
        let shown = Arc::new(ShownDrawing::moved_by(&drawing(wire), &motion));
        let place = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let centre = egui::pos2(50.0, 50.0);

        let values = values_at(&moving, &motion, 1.0);
        // The group's track takes the place of its own 0.5: 0.625 at beat 1, by the dot's own 0.8.
        assert!((shown.shapes[0].opacity_in(&values) - 0.5).abs() < 1e-6);
        let placed = drawn_with(Arc::clone(&shown), place, &values);
        assert_eq!(
            placed.shape_at(centre).as_ref().map(Id::as_str),
            Some("dot")
        );
        let hidden = values_at(&moving, &motion, 2.0);
        assert!(!shown.shapes[0].shown(&hidden));
        let placed = drawn_with(Arc::clone(&shown), place, &hidden);
        assert_eq!(placed.shape_at(centre), None);
    }

    #[test]
    fn an_arrow_whose_stroke_width_a_track_moves_has_heads_made_for_the_width_of_the_pass() {
        let wire = json!({"view": [0, 0, 100, 100], "shapes": [
            {"id": "pointer", "line": [0, 50, 100, 50], "arrow": "end"}
        ]});
        let widening = tracks(json!([
            {"clock": "song", "item": "bars", "shape": "pointer", "property": "stroke_width",
             "keys": [[0, 1], [4, 5]]}
        ]));
        let motion = Motion::of(&widening).unwrap();
        let shown = ShownDrawing::moved_by(&drawing(wire), &motion);
        let shape = &shown.shapes[0];
        let head_length = |width: f64| {
            let Some(Form::Path { heads, .. }) = shape.reshaped(width) else {
                panic!("made again");
            };
            100.0 - heads[0][1][0]
        };
        let values = values_at(&widening, &motion, 2.0);
        assert_eq!(shape.width_in(&values), Some(3.0));
        // Five widths long, as a head made with the shape is.
        assert!((head_length(3.0) - 15.0).abs() < 1e-9);
        assert!((head_length(5.0) - 25.0).abs() < 1e-9);
    }
}
