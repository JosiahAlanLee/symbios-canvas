//! Drawings (canvas #48): a 2D scene of shapes in the drawing's own units, as the kind `draw` carries it.
//!
//! - A drawing is `{"kind": "draw", "view": [x, y, w, h], "size": [w, h], "shapes": [...]}` ([`Drawing`]): its
//!   units are those of `view`, an SVG view box whose y grows downward, and the canvas draws it at `size` points,
//!   or at the view's width and height taken as points, narrowed to the board, keeping its shape. The store keeps it
//!   as the JSON object of its fields, `size` left out when not given ([`read_draw`]).
//! - A shape is an object of exactly one geometry key, `line`, `polyline`, `polygon`, `rect`, `circle`, `arc`,
//!   `curve`, `text` or `group` ([`Geometry`]), with the fields its geometry takes and the fields every shape takes:
//!   `id`, `stroke`, `stroke_width`, `fill`, `opacity`, `arrow` and `tip` ([`Shape`]).
//! - A group's shapes are drawn moved, turned and scaled as SVG's translate, rotate and scale do, in that order, and
//!   take its stroke, stroke width, fill and tip where they give none; its opacity multiplies theirs.
//!
//! Reading copies nothing and is counted as it goes, as a table's cells are: it stops past [`MAX_DRAW_SHAPES`]
//! shapes or [`MAX_DRAW_POINTS`] points, with [`Code::TooLarge`]
//! ([`content_cap_failure`](crate::content_cap_failure)). The drawings one call carries share one budget of each
//! while a [`SharedCells`](crate::SharedCells) lives, as tables share their cells; one read from a file's or the
//! store's bytes ([`read_draw`]) travels by its hash and keeps a budget of its own. What reads but breaks a rule is
//! [`Code::BadContent`] at its place, such as `content.shapes[4].group[1].fill` ([`Drawing::check`]): a number that is
//! not finite or past [`MAX_NUMBER`] in magnitude, a view narrower or lower than [`MIN_VIEW_SIDE`], a colour no name
//! and no `#rrggbb`, a polygon whose edges cross, a group deeper than [`MAX_GROUP_DEPTH`], an id given twice.

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;

use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use crate::{
    Code, Color, Failure, Id, MAX_DRAW_POINTS, MAX_DRAW_SHAPES, MAX_SHAPE_POINTS, check_label,
};

/// The largest magnitude a number of a drawing may have: its view's, its size's and its shapes' numbers alike.
pub const MAX_NUMBER: f64 = 1_000_000.0;

/// The least width and height of a drawing's view, in its units: a view this small, drawn at the largest size,
/// still scales its numbers to finite points.
pub const MIN_VIEW_SIDE: f64 = 1e-6;

/// The deepest groups go in a drawing: a group inside this many groups is refused.
pub const MAX_GROUP_DEPTH: usize = 16;

/// A text's size in the drawing's units when it gives none, as SVG's default font size.
pub const TEXT_SIZE: f64 = 16.0;

/// A drawing: shapes in its own units, inside a view box the canvas scales to its place.
///
/// ```json
/// {"view": [0, 0, 100, 60], "size": [300, 180],
///  "shapes": [{"id": "dot", "circle": [50, 30, 8], "fill": "red"}, {"text": "C", "at": [50, 52]}]}
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// The view box, `[x, y, w, h]`: the top left corner and the width and height of what is drawn, in the drawing's
    /// units, as an SVG `viewBox`; y grows downward. The width and the height are at least [`MIN_VIEW_SIDE`].
    pub view: [f64; 4],
    /// The size it is drawn at, `[w, h]` in points, at most 2,048 points on its longer side and narrowed to the
    /// board's width, both keeping its shape; the view's width and height taken as points when not given. A view of
    /// another shape is fitted into it and centred, as SVG's default `xMidYMid meet` does.
    pub size: Option<[f64; 2]>,
    /// The shapes, drawn in their order, each over the ones before it.
    pub shapes: Vec<Shape>,
}

impl Drawing {
    /// The size it is given, in points, before the canvas holds it to its largest and the board narrows it: `size`,
    /// or the view's width and height.
    pub fn drawn_size(&self) -> [f64; 2] {
        self.size.unwrap_or([self.view[2], self.view[3]])
    }

    /// How many shapes it holds, its groups and what they hold counted.
    pub fn count(&self) -> usize {
        count_shapes(&self.shapes)
    }

    /// How many points its shapes give together ([`Shape::points`]).
    pub fn points(&self) -> usize {
        let mut points = 0;
        walk(&self.shapes, &mut |shape| points += shape.points());
        points
    }

    /// The id of each of its shapes that gives one, its groups' among them, with whether it is a group (canvas #50:
    /// what a track names by `shape`). An id that is not one, which a check refuses, is passed over.
    pub fn shape_ids(&self) -> std::collections::HashMap<Id, bool> {
        let mut ids = std::collections::HashMap::new();
        walk(&self.shapes, &mut |shape| {
            if let Some(id) = shape.id.as_deref().and_then(|id| Id::new(id).ok()) {
                ids.entry(id)
                    .or_insert(matches!(shape.geometry, Geometry::Group(_)));
            }
        });
        ids
    }

    /// Whether it keeps its rules: a view of finite numbers whose width and height are at least [`MIN_VIEW_SIDE`], a
    /// size above 0 when it has one, at most [`MAX_DRAW_SHAPES`] shapes and [`MAX_DRAW_POINTS`] points, [`Code::TooLarge`] past them, and
    /// each shape as its rules say ([`Shape`]), each id given once. Each fault but the caps is [`Code::BadContent`] at
    /// its place, such as `content.shapes[4].group[1].fill`; an id that does not keep the rules for ids is
    /// [`Code::BadId`], and words past [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES) are [`Code::TooLarge`], at their
    /// places too.
    pub fn check(&self) -> Result<(), Failure> {
        check_numbers("content.view", &self.view)?;
        if self.view[2] < MIN_VIEW_SIDE || self.view[3] < MIN_VIEW_SIDE {
            return Err(bad(
                format!(
                    "`content.view` is {:?}, and its width and height are at least {MIN_VIEW_SIDE}",
                    self.view
                ),
                "give the view as [x, y, w, h]: its top left corner, then its width and height in the drawing's units",
            ));
        }
        if let Some(size) = &self.size {
            check_numbers("content.size", size)?;
            if size[0] <= 0.0 || size[1] <= 0.0 {
                return Err(bad(
                    format!("`content.size` is {size:?}, and a drawing's size is above 0 each way"),
                    "give the size the drawing is drawn at as [w, h] in points, or leave it out for the view's",
                ));
            }
        }
        if self.count() > MAX_DRAW_SHAPES {
            return Err(shapes_too_many());
        }
        if self.points() > MAX_DRAW_POINTS {
            return Err(points_too_many());
        }
        let mut ids = HashSet::new();
        for (index, shape) in self.shapes.iter().enumerate() {
            shape.check(&format!("content.shapes[{index}]"), 0, &mut ids)?;
        }
        Ok(())
    }
}

/// Every shape of `shapes`, groups before what they hold, in their order.
fn walk<'a>(shapes: &'a [Shape], visit: &mut impl FnMut(&'a Shape)) {
    for shape in shapes {
        visit(shape);
        if let Geometry::Group(inner) = &shape.geometry {
            walk(inner, visit);
        }
    }
}

/// How many shapes `shapes` hold, groups and what they hold counted.
fn count_shapes(shapes: &[Shape]) -> usize {
    let mut count = 0;
    walk(shapes, &mut |_| count += 1);
    count
}

/// The geometry of a shape: what it is, by its one geometry key, with that key's numbers.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// `line`: `[x1, y1, x2, y2]`.
    Line([f64; 4]),
    /// `polyline`: two points or more, `[[x, y], ...]`, joined in their order.
    Polyline(Vec<[f64; 2]>),
    /// `polygon`: three points or more, joined in their order and closed; its edges do not cross.
    Polygon(Vec<[f64; 2]>),
    /// `rect`: `[x, y, w, h]`, its top left corner and its width and height, at least 0; with `radius`, rounded.
    Rect([f64; 4]),
    /// `circle`: `[cx, cy, r]`, its centre and its radius, at least 0.
    Circle([f64; 3]),
    /// `arc`: `[cx, cy, r, from, to]`, from the angle `from` to `to`, in degrees, clockwise from the x axis (y down),
    /// at most 360 apart. A stroke draws the curve; a fill fills the slice to the centre, or with `inner` the band
    /// between `inner` and `r`.
    Arc([f64; 5]),
    /// `curve`: a quadratic Bézier curve of three points, or a cubic one of four. A fill fills it closed by the line
    /// between its ends.
    Curve(Vec<[f64; 2]>),
    /// `text`: the words, one line, placed at `at`.
    Text(String),
    /// `group`: shapes drawn moved, turned and scaled together, with what they do not give taken from the group.
    Group(Vec<Shape>),
}

impl Geometry {
    /// Its key, as a shape carries it.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Line(_) => "line",
            Self::Polyline(_) => "polyline",
            Self::Polygon(_) => "polygon",
            Self::Rect(_) => "rect",
            Self::Circle(_) => "circle",
            Self::Arc(_) => "arc",
            Self::Curve(_) => "curve",
            Self::Text(_) => "text",
            Self::Group(_) => "group",
        }
    }
}

/// The geometry keys, in the order the protocol lists them.
pub const GEOMETRIES: [&str; 9] = [
    "line", "polyline", "polygon", "rect", "circle", "arc", "curve", "text", "group",
];

/// Where an arrow's head is drawn on a line, a polyline, an arc or a curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrow {
    /// At its first point.
    Start,
    /// At its last point.
    End,
    /// At both.
    Both,
}

/// How a text sits on its point across.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    /// Its left end on the point.
    Left,
    /// Its middle on the point.
    Center,
    /// Its right end on the point.
    Right,
}

/// How a text sits on its point up and down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Valign {
    /// Its top on the point.
    Top,
    /// Its middle on the point.
    Middle,
    /// Its bottom on the point.
    Bottom,
}

/// A group's scale: one number for both ways, or `[sx, sy]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// The same both ways.
    Both(f64),
    /// Across, then up and down.
    Each([f64; 2]),
}

impl Scale {
    /// Its two numbers, across and up and down.
    pub fn pair(self) -> [f64; 2] {
        match self {
            Self::Both(both) => [both, both],
            Self::Each(each) => each,
        }
    }
}

impl Serialize for Scale {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Both(both) => serializer.serialize_f64(*both),
            Self::Each(each) => each.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Scale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = Scale;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a group's scale: a number, or [sx, sy]")
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Scale, E> {
                Ok(Scale::Both(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Scale, E> {
                Ok(Scale::Both(value as f64))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Scale, E> {
                Ok(Scale::Both(value as f64))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Scale, A::Error> {
                <[f64; 2]>::deserialize(de::value::SeqAccessDeserializer::new(seq)).map(Scale::Each)
            }
        }

        deserializer.deserialize_any(Read)
    }
}

/// One shape of a drawing: its geometry ([`Geometry`]), the fields its geometry takes, and the fields every shape
/// takes, each optional.
///
/// ```json
/// {"id": "root", "circle": [50, 30, 8], "fill": "red", "stroke": "#202020", "stroke_width": 2, "tip": "the root"}
/// {"group": [{"line": [0, 0, 10, 0], "arrow": "end"}], "move": [50, 50], "turn": 30, "scale": 2, "stroke": "blue"}
/// ```
///
/// A field its geometry does not take, such as `radius` on a circle, reads, and is [`Code::BadContent`] at its place
/// ([`Drawing::check`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// What it is.
    pub geometry: Geometry,
    /// Its id, unique in its item, its groups' shapes included, of the same form as an item's id; a click on it names
    /// it. A shape without one counts, for a click, as its innermost group that has one.
    pub id: Option<String>,
    /// The colour of its line ([`Color`]): a name the canvas shades for its theme, or `#rrggbb`. A shape with neither
    /// stroke nor fill, its groups' counted, is stroked in the theme's text colour.
    pub stroke: Option<String>,
    /// The width of its line in the drawing's units, scaled as it is drawn; 1 when not given.
    pub stroke_width: Option<f64>,
    /// The colour it is filled with ([`Color`]); a text's words are drawn in it.
    pub fill: Option<String>,
    /// How opaque it is, 0 to 1, multiplied by its groups'; 1 when not given.
    pub opacity: Option<f64>,
    /// Where a line, a polyline, an arc or a curve has an arrow's head, in its stroke's colour, sized from its width.
    pub arrow: Option<Arrow>,
    /// Words shown in a tooltip while the pointer is over it, at most [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES).
    pub tip: Option<String>,
    /// A rectangle's corners' radius, at least 0.
    pub radius: Option<f64>,
    /// An arc's inner radius, from 0 to below its radius: its fill is the band between the two.
    pub inner: Option<f64>,
    /// Where a text is placed, `[x, y]`, which it sits on as `align` and `valign` say.
    pub at: Option<[f64; 2]>,
    /// A text's height in the drawing's units, above 0; [`TEXT_SIZE`] when not given.
    pub size: Option<f64>,
    /// How a text sits on its point across; [`Align::Center`] when not given.
    pub align: Option<Align>,
    /// How a text sits on its point up and down; [`Valign::Middle`] when not given.
    pub valign: Option<Valign>,
    /// A text's patch ([`Color`]): drawn behind its words as the canvas measures them, a little larger, its corners
    /// rounded, so that a label reads over a picture without its writer guessing how wide its words are; none when
    /// not given. It takes the shape's opacity, as its words do.
    pub background: Option<String>,
    /// A group's move, `[dx, dy]`, as SVG's translate: `move` on the wire.
    pub moved: Option<[f64; 2]>,
    /// A group's turn, in degrees, clockwise (y down), round its own origin, as SVG's rotate.
    pub turn: Option<f64>,
    /// A group's scale, round its own origin, as SVG's scale: a number, or `[sx, sy]`.
    pub scale: Option<Scale>,
}

impl Shape {
    /// A shape of `geometry` with none of the other fields.
    pub fn new(geometry: Geometry) -> Self {
        Self {
            geometry,
            id: None,
            stroke: None,
            stroke_width: None,
            fill: None,
            opacity: None,
            arrow: None,
            tip: None,
            radius: None,
            inner: None,
            at: None,
            size: None,
            align: None,
            valign: None,
            background: None,
            moved: None,
            turn: None,
            scale: None,
        }
    }

    /// How many points it gives, as [`MAX_SHAPE_POINTS`] and [`MAX_DRAW_POINTS`] count them: a polyline's, a
    /// polygon's or a curve's points, a line's two, one for any other shape but a group, whose shapes count their
    /// own.
    pub fn points(&self) -> usize {
        match &self.geometry {
            Geometry::Polyline(points) | Geometry::Polygon(points) | Geometry::Curve(points) => {
                points.len()
            }
            Geometry::Line(_) => 2,
            Geometry::Rect(_) | Geometry::Circle(_) | Geometry::Arc(_) | Geometry::Text(_) => 1,
            Geometry::Group(_) => 0,
        }
    }

    /// Its fields as they are written, with whether each is given, but its geometry: those its geometry takes first,
    /// then those every shape takes.
    fn fields(&self) -> [(&'static str, bool); 15] {
        [
            ("radius", self.radius.is_some()),
            ("inner", self.inner.is_some()),
            ("at", self.at.is_some()),
            ("size", self.size.is_some()),
            ("align", self.align.is_some()),
            ("valign", self.valign.is_some()),
            ("background", self.background.is_some()),
            ("move", self.moved.is_some()),
            ("turn", self.turn.is_some()),
            ("scale", self.scale.is_some()),
            ("arrow", self.arrow.is_some()),
            ("id", self.id.is_some()),
            ("stroke", self.stroke.is_some()),
            ("stroke_width", self.stroke_width.is_some()),
            ("fill", self.fill.is_some()),
        ]
    }

    /// Whether it keeps its rules, at `place`, inside `depth` groups, its id not among `ids`, which takes it.
    fn check(&self, place: &str, depth: usize, ids: &mut HashSet<String>) -> Result<(), Failure> {
        let key = self.geometry.key();
        let own: &[&str] = match &self.geometry {
            Geometry::Rect(_) => &["radius"],
            Geometry::Arc(_) => &["inner", "arrow"],
            Geometry::Text(_) => &["at", "size", "align", "valign", "background"],
            Geometry::Group(_) => &["move", "turn", "scale"],
            Geometry::Line(_) | Geometry::Polyline(_) | Geometry::Curve(_) => &["arrow"],
            Geometry::Polygon(_) | Geometry::Circle(_) => &[],
        };
        const SPECIFIC: [&str; 11] = [
            "radius",
            "inner",
            "at",
            "size",
            "align",
            "valign",
            "background",
            "move",
            "turn",
            "scale",
            "arrow",
        ];
        if let Some((field, _)) = self
            .fields()
            .iter()
            .find(|(field, given)| *given && SPECIFIC.contains(field) && !own.contains(field))
        {
            return Err(bad(
                format!("`{place}` is a {key}, which takes no `{field}`"),
                field_hint(field),
            ));
        }
        if let Some(id) = &self.id {
            if let Err(error) = Id::new(id.as_str()) {
                return Err(Failure::new(
                    Code::BadId,
                    format!("`{place}.id` is {id:?}: {error}"),
                    "give a shape an id as an item's: letters, digits, `-` and `_`, at most 64 bytes",
                ));
            }
            if !ids.insert(id.clone()) {
                return Err(bad(
                    format!("`{place}.id` is `{id}`, which a shape before it in the item has"),
                    "give each shape of a drawing an id of its own, its groups' shapes included",
                ));
            }
        }
        for (field, color) in [
            ("stroke", &self.stroke),
            ("fill", &self.fill),
            ("background", &self.background),
        ] {
            if let Some(color) = color
                && Color::parse(color).is_none()
            {
                return Err(bad(
                    format!(
                        "`{place}.{field}` is {color:?}, and a colour is {}",
                        colors_listed()
                    ),
                    "name a colour the canvas shades for its theme, or give #rrggbb in hexadecimal digits, drawn as \
                     given",
                ));
            }
        }
        if let Some(width) = self.stroke_width {
            check_number(&format!("{place}.stroke_width"), width)?;
            if width < 0.0 {
                return Err(bad(
                    format!(
                        "`{place}.stroke_width` is {width}, and a stroke's width is at least 0"
                    ),
                    "give the width of the line in the drawing's units, or leave it out for 1",
                ));
            }
        }
        if let Some(opacity) = self.opacity
            && !(0.0..=1.0).contains(&opacity)
        {
            return Err(bad(
                format!("`{place}.opacity` is {opacity}, and an opacity is 0 to 1"),
                "give an opacity from 0, unseen, to 1, opaque, or leave it out for 1",
            ));
        }
        if let Some(tip) = &self.tip {
            check_label(&format!("tip of `{place}`"), tip)?;
        }
        let points = self.points();
        if points > MAX_SHAPE_POINTS {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "`{place}` gives {points} points, past the cap of {MAX_SHAPE_POINTS} a shape"
                ),
                "split the shape into several, or give fewer points",
            ));
        }
        let at = format!("{place}.{key}");
        match &self.geometry {
            Geometry::Line(line) => check_numbers(&at, line)?,
            Geometry::Polyline(points) => check_points(&at, points, 2, "two")?,
            Geometry::Polygon(points) => {
                check_points(&at, points, 3, "three")?;
                if crosses(points) {
                    return Err(bad(
                        format!("`{at}` has edges that cross or overlap, and a polygon's do not"),
                        "split the polygon into polygons whose edges do not cross, or give its points in order \
                         round its edge",
                    ));
                }
            }
            Geometry::Rect(rect) => {
                check_numbers(&at, rect)?;
                if rect[2] < 0.0 || rect[3] < 0.0 {
                    return Err(bad(
                        format!(
                            "`{at}` is {rect:?}, and a rectangle's width and height are at least 0"
                        ),
                        "give a rectangle as [x, y, w, h]: its top left corner, then its width and height",
                    ));
                }
                if let Some(radius) = self.radius {
                    check_number(&format!("{place}.radius"), radius)?;
                    if radius < 0.0 {
                        return Err(bad(
                            format!(
                                "`{place}.radius` is {radius}, and a corner's radius is at least 0"
                            ),
                            "give the radius of the rounded corners, or leave it out for square ones",
                        ));
                    }
                }
            }
            Geometry::Circle(circle) => {
                check_numbers(&at, circle)?;
                if circle[2] < 0.0 {
                    return Err(bad(
                        format!("`{at}` is {circle:?}, and a circle's radius is at least 0"),
                        "give a circle as [cx, cy, r]",
                    ));
                }
            }
            Geometry::Arc(arc) => {
                check_numbers(&at, arc)?;
                let [_, _, radius, from, to] = *arc;
                if radius < 0.0 || (to - from).abs() > 360.0 {
                    return Err(bad(
                        format!(
                            "`{at}` is {arc:?}, and an arc's radius is at least 0 and its ends at most 360 degrees \
                             apart"
                        ),
                        "give an arc as [cx, cy, r, from, to], the angles in degrees, clockwise from the x axis",
                    ));
                }
                if let Some(inner) = self.inner {
                    check_number(&format!("{place}.inner"), inner)?;
                    if !(0.0..radius).contains(&inner) {
                        return Err(bad(
                            format!(
                                "`{place}.inner` is {inner}, and an arc's inner radius is from 0 to below its radius, \
                                 {radius}"
                            ),
                            "give the inner radius of the band the arc fills, or leave it out to fill the slice",
                        ));
                    }
                }
            }
            Geometry::Curve(points) => {
                check_numbers(&at, points.as_flattened())?;
                if !(3..=4).contains(&points.len()) {
                    return Err(bad(
                        format!(
                            "`{at}` gives {} points, and a curve has three, a quadratic one, or four, a cubic one",
                            points.len()
                        ),
                        "give a curve as [start, control, end] or [start, control, control, end]",
                    ));
                }
            }
            Geometry::Text(text) => {
                check_label(&format!("text of `{place}`"), text)?;
                if text.contains(['\n', '\r']) {
                    return Err(bad(
                        format!("`{at}` holds a line end, and a drawing's text is one line"),
                        "give each line as a text of its own, at its own `at`",
                    ));
                }
                let Some(point) = &self.at else {
                    return Err(bad(
                        format!("`{place}` is a text with no `at`"),
                        "give the point the text sits on: \"at\": [x, y]",
                    ));
                };
                check_numbers(&format!("{place}.at"), point)?;
                if let Some(size) = self.size {
                    check_number(&format!("{place}.size"), size)?;
                    if size <= 0.0 {
                        return Err(bad(
                            format!("`{place}.size` is {size}, and a text's size is above 0"),
                            "give the text's height in the drawing's units, or leave it out for 16",
                        ));
                    }
                }
            }
            Geometry::Group(shapes) => {
                if depth >= MAX_GROUP_DEPTH {
                    return Err(bad(
                        format!(
                            "`{place}` is a group inside {depth} groups, and groups go at most {MAX_GROUP_DEPTH} deep"
                        ),
                        "draw it with fewer groups inside one another",
                    ));
                }
                if let Some(moved) = &self.moved {
                    check_numbers(&format!("{place}.move"), moved)?;
                }
                if let Some(turn) = self.turn {
                    check_number(&format!("{place}.turn"), turn)?;
                }
                if let Some(scale) = self.scale {
                    check_numbers(&format!("{place}.scale"), &scale.pair())?;
                }
                for (index, shape) in shapes.iter().enumerate() {
                    shape.check(&format!("{at}[{index}]"), depth + 1, ids)?;
                }
            }
        }
        Ok(())
    }
}

/// What to do about a field a shape's geometry does not take.
fn field_hint(field: &str) -> &'static str {
    match field {
        "radius" => "`radius` rounds a rectangle's corners: leave it out of other shapes",
        "inner" => "`inner` makes an arc's fill a band: leave it out of other shapes",
        "arrow" => {
            "`arrow` is for a line, a polyline, an arc or a curve: leave it out of other shapes"
        }
        "move" | "turn" | "scale" => {
            "`move`, `turn` and `scale` are a group's: put the shape in a group to move it"
        }
        _ => {
            "`at`, `size`, `align`, `valign` and `background` are a text's: leave them out of other shapes"
        }
    }
}

/// The colours a shape may name, as a message lists them.
fn colors_listed() -> String {
    let names: Vec<&str> = crate::ColorName::ALL
        .iter()
        .map(|name| name.name())
        .collect();
    format!("one of {}, or #rrggbb", names.join(", "))
}

/// A [`Code::BadContent`] failure.
fn bad(message: impl Into<String>, hint: impl Into<String>) -> Failure {
    Failure::new(Code::BadContent, message, hint)
}

/// Whether `number`, at `place`, is finite and at most [`MAX_NUMBER`] in magnitude, [`Code::BadContent`] otherwise.
fn check_number(place: &str, number: f64) -> Result<(), Failure> {
    if number.is_finite() && number.abs() <= MAX_NUMBER {
        return Ok(());
    }
    Err(bad(
        format!(
            "`{place}` holds {number}, and a drawing's numbers are at most 1,000,000 in magnitude"
        ),
        "choose the drawing's units so that its numbers stay within a million: its view and `size` scale it",
    ))
}

/// Whether each of `numbers`, at `place`, keeps to [`check_number`].
fn check_numbers(place: &str, numbers: &[f64]) -> Result<(), Failure> {
    numbers
        .iter()
        .try_for_each(|number| check_number(place, *number))
}

/// Whether the points of a polyline or a polygon, at `place`, are `least` or more, which `said` says, and their
/// numbers keep to [`check_number`].
fn check_points(place: &str, points: &[[f64; 2]], least: usize, said: &str) -> Result<(), Failure> {
    check_numbers(place, points.as_flattened())?;
    if points.len() < least {
        return Err(bad(
            format!(
                "`{place}` gives {} points, and it needs {said} or more",
                points.len()
            ),
            "give its points as [[x, y], ...]",
        ));
    }
    Ok(())
}

/// Whether the edges of the polygon `points`, closed, cross or overlap: two edges that are not next to each other
/// meet anywhere, or two that are overlap along a line, past the point they share. A point given twice in a row,
/// the last as the first included, is one point, and points in a line along the edge are fine, so that collinear
/// and repeated points are not crossings. A polygon of fewer than three points apart, as all of its points on one
/// line, overlaps itself.
pub fn crosses(points: &[[f64; 2]]) -> bool {
    let mut corners: Vec<[f64; 2]> = Vec::with_capacity(points.len());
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
        return true;
    }
    // Each edge by the least x it reaches, so that an edge meets only those that start before it ends.
    let mut edges: Vec<usize> = (0..count).collect();
    let low = |edge: usize| corners[edge][0].min(corners[(edge + 1) % count][0]);
    let high = |edge: usize| corners[edge][0].max(corners[(edge + 1) % count][0]);
    edges.sort_by(|a, b| low(*a).total_cmp(&low(*b)));
    for (at, &one) in edges.iter().enumerate() {
        let (a, b) = (corners[one], corners[(one + 1) % count]);
        for &other in &edges[at + 1..] {
            if low(other) > high(one) {
                break;
            }
            let (c, d) = (corners[other], corners[(other + 1) % count]);
            let next = (one + 1) % count == other || (other + 1) % count == one;
            if next {
                // Edges that share a point cross when they fold back over each other along a line.
                let (shared, from_one, from_other) = if (one + 1) % count == other {
                    (b, a, d)
                } else {
                    (a, b, c)
                };
                if orient(shared, from_one, from_other) == 0.0
                    && dot(sub(from_one, shared), sub(from_other, shared)) > 0.0
                {
                    return true;
                }
            } else if segments_meet(a, b, c, d) {
                return true;
            }
        }
    }
    false
}

/// `a` less `b`.
fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// The dot product of `a` and `b`.
fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// Twice the signed area of the triangle `a`, `b`, `c`: its sign says on which side of `a` to `b` the point `c` is.
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Whether `p`, on the line through `a` and `b`, is on the segment between them.
fn within(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    p[0] >= a[0].min(b[0])
        && p[0] <= a[0].max(b[0])
        && p[1] >= a[1].min(b[1])
        && p[1] <= a[1].max(b[1])
}

/// Whether the segments `a`-`b` and `c`-`d` meet: cross, touch or overlap.
fn segments_meet(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (d1, d2) = (orient(c, d, a), orient(c, d, b));
    let (d3, d4) = (orient(a, b, c), orient(a, b, d));
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    (d1 == 0.0 && within(c, d, a))
        || (d2 == 0.0 && within(c, d, b))
        || (d3 == 0.0 && within(a, b, c))
        || (d4 == 0.0 && within(a, b, d))
}

impl Serialize for Shape {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let given = 1
            + self.fields().iter().filter(|(_, given)| *given).count()
            + usize::from(self.opacity.is_some())
            + usize::from(self.tip.is_some());
        let mut map = serializer.serialize_map(Some(given))?;
        let key = self.geometry.key();
        match &self.geometry {
            Geometry::Line(line) => map.serialize_entry(key, line)?,
            Geometry::Polyline(points) | Geometry::Polygon(points) | Geometry::Curve(points) => {
                map.serialize_entry(key, points)?;
            }
            Geometry::Rect(rect) => map.serialize_entry(key, rect)?,
            Geometry::Circle(circle) => map.serialize_entry(key, circle)?,
            Geometry::Arc(arc) => map.serialize_entry(key, arc)?,
            Geometry::Text(text) => map.serialize_entry(key, text)?,
            Geometry::Group(shapes) => map.serialize_entry(key, shapes)?,
        }
        if let Some(radius) = &self.radius {
            map.serialize_entry("radius", radius)?;
        }
        if let Some(inner) = &self.inner {
            map.serialize_entry("inner", inner)?;
        }
        if let Some(at) = &self.at {
            map.serialize_entry("at", at)?;
        }
        if let Some(size) = &self.size {
            map.serialize_entry("size", size)?;
        }
        if let Some(align) = &self.align {
            map.serialize_entry("align", align)?;
        }
        if let Some(valign) = &self.valign {
            map.serialize_entry("valign", valign)?;
        }
        if let Some(background) = &self.background {
            map.serialize_entry("background", background)?;
        }
        if let Some(moved) = &self.moved {
            map.serialize_entry("move", moved)?;
        }
        if let Some(turn) = &self.turn {
            map.serialize_entry("turn", turn)?;
        }
        if let Some(scale) = &self.scale {
            map.serialize_entry("scale", scale)?;
        }
        if let Some(arrow) = &self.arrow {
            map.serialize_entry("arrow", arrow)?;
        }
        if let Some(id) = &self.id {
            map.serialize_entry("id", id)?;
        }
        if let Some(stroke) = &self.stroke {
            map.serialize_entry("stroke", stroke)?;
        }
        if let Some(width) = &self.stroke_width {
            map.serialize_entry("stroke_width", width)?;
        }
        if let Some(fill) = &self.fill {
            map.serialize_entry("fill", fill)?;
        }
        if let Some(opacity) = &self.opacity {
            map.serialize_entry("opacity", opacity)?;
        }
        if let Some(tip) = &self.tip {
            map.serialize_entry("tip", tip)?;
        }
        map.end()
    }
}

/// Every field a shape reads, its geometry keys first, as a message lists them.
pub const SHAPE_FIELDS: [&str; 26] = [
    "line",
    "polyline",
    "polygon",
    "rect",
    "circle",
    "arc",
    "curve",
    "text",
    "group",
    "radius",
    "inner",
    "at",
    "size",
    "align",
    "valign",
    "background",
    "move",
    "turn",
    "scale",
    "arrow",
    "id",
    "stroke",
    "stroke_width",
    "fill",
    "opacity",
    "tip",
];

thread_local! {
    /// The shapes and the points the drawings a call carries, read on this thread, may still hold together, while a
    /// [`SharedCells`](crate::SharedCells) lives; none otherwise, when each has [`MAX_DRAW_SHAPES`] and
    /// [`MAX_DRAW_POINTS`] of its own. One read from a file's or the store's bytes ([`read_draw`]) never counts
    /// against it.
    static SHARED_DRAW: Cell<Option<[usize; 2]>> = const { Cell::new(None) };
}

/// Begins one budget of [`MAX_DRAW_SHAPES`] shapes and [`MAX_DRAW_POINTS`] points for the drawings read on this
/// thread, and gives back what was left before, for [`end_shared`].
pub(crate) fn begin_shared() -> Option<[usize; 2]> {
    SHARED_DRAW.replace(Some([MAX_DRAW_SHAPES, MAX_DRAW_POINTS]))
}

/// Ends the budget [`begin_shared`] began, giving back what was left before it.
pub(crate) fn end_shared(before: Option<[usize; 2]>) {
    SHARED_DRAW.set(before);
}

/// What reading a drawing's shapes may still take: shapes and points, each spent as it is read, from its own caps, or
/// for one a call carries, from what the drawings before it in the call left, when that is less.
struct Budget {
    shapes: Cell<usize>,
    points: Cell<usize>,
    /// What it began with, shapes and points.
    start: [usize; 2],
    /// What the call's drawings had left when it began, while a [`SharedCells`](crate::SharedCells) lives.
    shared: Option<[usize; 2]>,
    /// The failures past the shapes and past the points: the drawing's own, or the call's where that binds tighter.
    past: [fn() -> Failure; 2],
}

impl Budget {
    /// The budget of a drawing read from a file's or the store's bytes, or of a shape read alone: its own
    /// [`MAX_DRAW_SHAPES`] shapes and [`MAX_DRAW_POINTS`] points, whatever a call shares.
    fn own() -> Self {
        Self::from([MAX_DRAW_SHAPES, MAX_DRAW_POINTS], None)
    }

    /// The budget of a drawing a call carries in its content: its own caps, or what the drawings before it in the
    /// call left, while a [`SharedCells`](crate::SharedCells) lives.
    fn in_call() -> Self {
        let shared = SHARED_DRAW.get();
        let start = shared.map_or([MAX_DRAW_SHAPES, MAX_DRAW_POINTS], |[shapes, points]| {
            [shapes.min(MAX_DRAW_SHAPES), points.min(MAX_DRAW_POINTS)]
        });
        Self::from(start, shared)
    }

    /// A budget that begins with `start`, out of what the call's drawings had left, `shared`, when they share one.
    fn from(start: [usize; 2], shared: Option<[usize; 2]>) -> Self {
        // Where what the drawings before left binds tighter than a drawing's own cap, running out is theirs.
        let past = [
            if start[0] < MAX_DRAW_SHAPES {
                call_shapes_too_many
            } else {
                shapes_too_many
            },
            if start[1] < MAX_DRAW_POINTS {
                call_points_too_many
            } else {
                points_too_many
            },
        ];
        Self {
            shapes: Cell::new(start[0]),
            points: Cell::new(start[1]),
            start,
            shared,
            past,
        }
    }

    /// Spends one shape, or fails past the cap.
    fn shape<E: de::Error>(&self) -> Result<(), E> {
        let left = self.shapes.get();
        if left == 0 {
            return Err(E::custom(self.past[0]().message));
        }
        self.shapes.set(left - 1);
        Ok(())
    }

    /// Spends `points` points, or fails past the cap.
    fn points<E: de::Error>(&self, points: usize) -> Result<(), E> {
        let left = self.points.get();
        if points > left {
            return Err(E::custom(self.past[1]().message));
        }
        self.points.set(left - points);
        Ok(())
    }

    /// Gives what was spent back to the call's budget, when one is shared.
    fn end(self) {
        if let Some([shapes, points]) = self.shared {
            SHARED_DRAW.set(Some([
                shapes - (self.start[0] - self.shapes.get()),
                points - (self.start[1] - self.points.get()),
            ]));
        }
    }
}

/// The failure of a drawing past [`MAX_DRAW_SHAPES`].
fn shapes_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "a drawing holds at most {MAX_DRAW_SHAPES} shapes, its groups and what they hold counted"
        ),
        "draw the part that matters, or split the drawing over several items",
    )
}

/// The failure of a drawing past [`MAX_DRAW_POINTS`].
fn points_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "a drawing's shapes give at most {MAX_DRAW_POINTS} points together: a polyline's, a polygon's or a \
             curve's points, a line's two, and one for each other shape but a group"
        ),
        "give fewer points, or split the drawing over several items",
    )
}

/// The failure for the drawings of one call that hold more shapes together than one drawing may.
fn call_shapes_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the drawings one call carries hold at most {MAX_DRAW_SHAPES} shapes together, their groups and what \
             they hold counted"
        ),
        CALL_HINT,
    )
}

/// The failure for the drawings of one call whose shapes give more points together than one drawing's may.
fn call_points_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the drawings one call carries give at most {MAX_DRAW_POINTS} points together, counted as each counts \
             its own"
        ),
        CALL_HINT,
    )
}

/// What to do about drawings that pass what one call may carry together.
const CALL_HINT: &str = "name a large drawing by its hash: keep it with `content_put` first, as `canvas board apply` \
                         does with each drawing a document carries";

/// The failure for a read that stopped where a drawing passed one of its caps, when `error` is that; none for any
/// other fault ([`content_cap_failure`](crate::content_cap_failure)).
pub(crate) fn cap_failure(error: &serde_json::Error) -> Option<Failure> {
    let message = error.to_string();
    [
        shapes_too_many(),
        points_too_many(),
        call_shapes_too_many(),
        call_points_too_many(),
    ]
    .into_iter()
    .find(|failure| message.starts_with(&failure.message))
    .map(|failure| Failure { message, ..failure })
}

/// A list of shapes, each read with its count and its points spent from the budget.
struct ShapesSeed<'b>(&'b Budget);

impl<'de> DeserializeSeed<'de> for ShapesSeed<'_> {
    type Value = Vec<Shape>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct Read<'b>(&'b Budget);

        impl<'de> Visitor<'de> for Read<'_> {
            type Value = Vec<Shape>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of shapes, each an object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Shape>, A::Error> {
                let mut shapes = Vec::new();
                while let Some(shape) = seq.next_element_seed(ShapeSeed(self.0))? {
                    shapes.push(shape);
                }
                Ok(shapes)
            }
        }

        deserializer.deserialize_seq(Read(self.0))
    }
}

/// A list of points, each `[x, y]`, spent from the budget as it is read.
struct PointsSeed<'b>(&'b Budget);

impl<'de> DeserializeSeed<'de> for PointsSeed<'_> {
    type Value = Vec<[f64; 2]>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct Read<'b>(&'b Budget);

        impl<'de> Visitor<'de> for Read<'_> {
            type Value = Vec<[f64; 2]>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of points, each [x, y]")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<[f64; 2]>, A::Error> {
                let mut points = Vec::new();
                while let Some(point) = seq.next_element::<[f64; 2]>()? {
                    self.0.points(1)?;
                    points.push(point);
                }
                Ok(points)
            }
        }

        deserializer.deserialize_seq(Read(self.0))
    }
}

/// A key of a shape.
struct Key(usize);

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl Visitor<'_> for Read {
            type Value = Key;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a field of a drawing's shape")
            }

            fn visit_str<E: de::Error>(self, key: &str) -> Result<Key, E> {
                SHAPE_FIELDS
                    .iter()
                    .position(|field| *field == key)
                    .map(Key)
                    .ok_or_else(|| {
                        E::custom(format!(
                            "unknown field `{key}` in a drawing's shape, which takes one of {} and its fields, and \
                             {}",
                            GEOMETRIES.join(", "),
                            SHAPE_FIELDS[9..].join(", ")
                        ))
                    })
            }
        }

        deserializer.deserialize_identifier(Read)
    }
}

/// One shape, its count and its points spent from the budget as it is read.
struct ShapeSeed<'b>(&'b Budget);

impl<'de> DeserializeSeed<'de> for ShapeSeed<'_> {
    type Value = Shape;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct Read<'b>(&'b Budget);

        impl<'de> Visitor<'de> for Read<'_> {
            type Value = Shape;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a drawing's shape: an object of one geometry key and its fields")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Shape, A::Error> {
                let budget = self.0;
                budget.shape()?;
                let mut geometry: Option<Geometry> = None;
                let mut shape = Shape::new(Geometry::Group(Vec::new()));
                let mut seen = [false; SHAPE_FIELDS.len()];
                while let Some(Key(key)) = map.next_key::<Key>()? {
                    let name = SHAPE_FIELDS[key];
                    if std::mem::replace(&mut seen[key], true) {
                        return Err(de::Error::custom(format!("a shape gives `{name}` twice")));
                    }
                    if key < GEOMETRIES.len()
                        && let Some(given) = &geometry
                    {
                        return Err(de::Error::custom(format!(
                            "a shape gives `{}` and `{name}`, and it is exactly one of {}",
                            given.key(),
                            GEOMETRIES.join(", ")
                        )));
                    }
                    match name {
                        "line" => {
                            let line: [f64; 4] = map.next_value()?;
                            budget.points(2)?;
                            geometry = Some(Geometry::Line(line));
                        }
                        "polyline" => {
                            geometry =
                                Some(Geometry::Polyline(map.next_value_seed(PointsSeed(budget))?));
                        }
                        "polygon" => {
                            geometry =
                                Some(Geometry::Polygon(map.next_value_seed(PointsSeed(budget))?));
                        }
                        "rect" => {
                            let rect: [f64; 4] = map.next_value()?;
                            budget.points(1)?;
                            geometry = Some(Geometry::Rect(rect));
                        }
                        "circle" => {
                            let circle: [f64; 3] = map.next_value()?;
                            budget.points(1)?;
                            geometry = Some(Geometry::Circle(circle));
                        }
                        "arc" => {
                            let arc: [f64; 5] = map.next_value()?;
                            budget.points(1)?;
                            geometry = Some(Geometry::Arc(arc));
                        }
                        "curve" => {
                            geometry =
                                Some(Geometry::Curve(map.next_value_seed(PointsSeed(budget))?));
                        }
                        "text" => {
                            let text: String = map.next_value()?;
                            budget.points(1)?;
                            geometry = Some(Geometry::Text(text));
                        }
                        "group" => {
                            geometry =
                                Some(Geometry::Group(map.next_value_seed(ShapesSeed(budget))?));
                        }
                        "radius" => shape.radius = Some(map.next_value()?),
                        "inner" => shape.inner = Some(map.next_value()?),
                        "at" => shape.at = Some(map.next_value()?),
                        "size" => shape.size = Some(map.next_value()?),
                        "align" => shape.align = Some(map.next_value()?),
                        "valign" => shape.valign = Some(map.next_value()?),
                        "background" => shape.background = Some(map.next_value()?),
                        "move" => shape.moved = Some(map.next_value()?),
                        "turn" => shape.turn = Some(map.next_value()?),
                        "scale" => shape.scale = Some(map.next_value()?),
                        "arrow" => shape.arrow = Some(map.next_value()?),
                        "id" => shape.id = Some(map.next_value()?),
                        "stroke" => shape.stroke = Some(map.next_value()?),
                        "stroke_width" => shape.stroke_width = Some(map.next_value()?),
                        "fill" => shape.fill = Some(map.next_value()?),
                        "opacity" => shape.opacity = Some(map.next_value()?),
                        _ => shape.tip = Some(map.next_value()?),
                    }
                }
                shape.geometry = geometry.ok_or_else(|| {
                    de::Error::custom(format!(
                        "a shape needs one geometry key: one of {}",
                        GEOMETRIES.join(", ")
                    ))
                })?;
                Ok(shape)
            }
        }

        deserializer.deserialize_map(Read(self.0))
    }
}

impl<'de> Deserialize<'de> for Shape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        ShapeSeed(&Budget::own()).deserialize(deserializer)
    }
}

/// A drawing's shapes as a call carries them, read with their count and their points capped, against what the
/// drawings before them in the call left while a [`SharedCells`](crate::SharedCells) lives.
pub(crate) fn capped_shapes<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Shape>>, D::Error> {
    let budget = Budget::in_call();
    let shapes = ShapesSeed(&budget).deserialize(deserializer)?;
    budget.end();
    Ok(Some(shapes))
}

/// A drawing's shapes as the store keeps them, read with their count and their points capped by its own budget.
fn stored_shapes<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Shape>>, D::Error> {
    ShapesSeed(&Budget::own())
        .deserialize(deserializer)
        .map(Some)
}

impl Serialize for Drawing {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2 + usize::from(self.size.is_some())))?;
        map.serialize_entry("view", &self.view)?;
        if let Some(size) = &self.size {
            map.serialize_entry("size", size)?;
        }
        map.serialize_entry("shapes", &self.shapes)?;
        map.end()
    }
}

/// A drawing as the store keeps it, the JSON object of its fields ([`Drawing`]): `view` and `shapes` there, `size`
/// when it has one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    view: [f64; 4],
    #[serde(default)]
    size: Option<[f64; 2]>,
    #[serde(deserialize_with = "stored_shapes")]
    shapes: Option<Vec<Shape>>,
}

impl<'de> Deserialize<'de> for Drawing {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = Stored::deserialize(deserializer)?;
        Ok(Self {
            view: stored.view,
            size: stored.size,
            shapes: stored.shapes.unwrap_or_default(),
        })
    }
}

/// A drawing as the store keeps it, the JSON object of its fields ([`Drawing`]), read with its shapes and their
/// points counted as they are read, and checked as a put of it is ([`Drawing::check`]). Its bytes are a file's or the
/// store's: it travels by its hash.
pub fn read_draw(bytes: &[u8]) -> Result<Drawing, Failure> {
    let drawing: Drawing = serde_json::from_slice(bytes).map_err(|error| {
        cap_failure(&error).unwrap_or_else(|| {
            bad(
                format!("the content is not a drawing, the JSON object of its fields: {error}"),
                "write a drawing as {\"view\": [0, 0, 100, 100], \"shapes\": [{\"circle\": [50, 50, 10]}]}, with \
                 `size` when it is drawn at a size of its own",
            )
        })
    })?;
    drawing.check()?;
    Ok(drawing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, content_cap_failure};
    use serde_json::{Value, json};

    /// The drawing `wire`, the JSON object of its fields, read as the store reads one, unchecked.
    fn drawing(wire: Value) -> Drawing {
        serde_json::from_value(wire).unwrap()
    }

    /// A drawing of one shape, `shape`, in a view of 100 by 100.
    fn of(shape: Value) -> Drawing {
        drawing(json!({"view": [0, 0, 100, 100], "shapes": [shape]}))
    }

    /// The code and the message of the failure a drawing of `shape` is refused with.
    fn refused(shape: Value) -> (Code, String) {
        let failure = of(shape.clone())
            .check()
            .expect_err(&format!("{shape} is taken"));
        (failure.code, failure.message)
    }

    #[test]
    fn every_shape_reads_back_the_same_from_its_wire_form_and_as_an_items_content() {
        let shapes = json!([
            {"line": [0.0, 0.0, 10.0, 5.5], "arrow": "end", "id": "l", "stroke": "red", "stroke_width": 2.0},
            {"polyline": [[0.0, 0.0], [5.0, 5.0], [10.0, 0.0]], "arrow": "both", "opacity": 0.5},
            {"polygon": [[0.0, 0.0], [10.0, 0.0], [5.0, 8.0]], "fill": "#33aa55", "tip": "a triangle"},
            {"rect": [1.0, 2.0, 30.0, 20.0], "radius": 4.0, "fill": "blue", "stroke": "gray"},
            {"circle": [50.0, 50.0, 8.0], "id": "dot", "fill": "teal"},
            {"arc": [50.0, 50.0, 40.0, -105.0, -75.0], "inner": 25.0, "fill": "yellow", "arrow": "start"},
            {"curve": [[0.0, 0.0], [5.0, 10.0], [10.0, 0.0], [15.0, 5.0]], "fill": "pink"},
            {"text": "Am", "at": [50.0, 10.0], "size": 12.0, "align": "left", "valign": "top", "fill": "purple"},
            {"text": "Before", "at": [4.0, 4.0], "background": "#101010", "fill": "#ffffff", "opacity": 0.8},
            {"group": [
                {"group": [{"circle": [0.0, 0.0, 1.0]}], "scale": [2.0, -1.0]},
                {"text": "x", "at": [0.0, 0.0]}
            ], "move": [10.0, 20.0], "turn": 30.0, "scale": 1.5, "id": "g", "stroke": "orange", "stroke_width": 0.5,
             "fill": "green", "opacity": 0.25, "tip": "the group"}
        ]);
        let wire =
            json!({"view": [0.0, 0.0, 100.0, 60.0], "size": [300.0, 180.0], "shapes": shapes});

        let read = drawing(wire.clone());
        read.check().unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), wire);
        assert_eq!(read.count(), 13);
        assert_eq!(read.points(), 2 + 3 + 3 + 1 + 1 + 1 + 4 + 1 + 1 + 1 + 1);
        assert_eq!(read.shapes[8].background.as_deref(), Some("#101010"));
        let Geometry::Group(inner) = &read.shapes[9].geometry else {
            panic!("a group reads as one");
        };
        assert_eq!(inner[0].scale, Some(Scale::Each([2.0, -1.0])));
        assert_eq!(read.shapes[9].scale, Some(Scale::Both(1.5)));
        let mut content = wire.clone();
        content["kind"] = json!("draw");
        let item: Content = serde_json::from_value(content.clone()).unwrap();
        assert_eq!(item, Content::Draw(read.clone()));
        assert_eq!(serde_json::to_value(&item).unwrap(), content);
        // The store keeps it as the JSON object of its fields, which reads back the same.
        assert_eq!(read_draw(&item.stored().unwrap()).unwrap(), read);
        // Without a size, none is written; a whole number reads as a number.
        let bare = drawing(json!({"view": [0, 0, 4, 3], "shapes": [{"line": [0, 0, 4, 3]}]}));
        assert_eq!(bare.size, None);
        assert_eq!(bare.drawn_size(), [4.0, 3.0]);
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({"view": [0.0, 0.0, 4.0, 3.0], "shapes": [{"line": [0.0, 0.0, 4.0, 3.0]}]})
        );
    }

    #[test]
    fn a_shape_that_does_not_read_is_refused_with_what_a_shape_takes() {
        for (wire, said) in [
            (
                json!({"circle": [0, 0, 1], "line": [0, 0, 1, 1]}),
                "exactly one of",
            ),
            (json!({"fill": "red"}), "needs one geometry key"),
            (
                json!({"circle": [0, 0, 1], "colour": "red"}),
                "unknown field `colour`",
            ),
            (json!({"circle": [0, 0]}), "invalid length 2"),
            (
                json!({"arrow": "middle", "line": [0, 0, 1, 1]}),
                "unknown variant `middle`",
            ),
            (
                json!({"group": [{"group": {"circle": [0, 0, 1]}}]}),
                "a list of shapes",
            ),
            (json!({"scale": "big", "group": []}), "a group's scale"),
        ] {
            let error =
                serde_json::from_value::<Drawing>(json!({"view": [0, 0, 1, 1], "shapes": [wire]}))
                    .unwrap_err()
                    .to_string();
            assert!(error.contains(said), "{wire}: {error}");
        }
        let content = serde_json::from_value::<Content>(json!({"kind": "draw", "shapes": []}))
            .unwrap_err()
            .to_string();
        assert!(content.contains("needs `view`"), "{content}");
        let both = serde_json::from_value::<Content>(json!({
            "kind": "draw", "view": [0, 0, 1, 1], "shapes": [], "hash": "4a7d1ed414474e40c3b2a19f0e5d6c7b"
        }))
        .unwrap_err()
        .to_string();
        assert!(both.contains("not both"), "{both}");
        let stored: Content = serde_json::from_value(
            json!({"kind": "draw", "hash": "4a7d1ed414474e40c3b2a19f0e5d6c7b"}),
        )
        .unwrap();
        assert!(matches!(
            stored,
            Content::Stored {
                kind: crate::Kind::Draw,
                ..
            }
        ));
    }

    #[test]
    fn each_rule_a_shape_breaks_is_refused_at_its_place() {
        let deep = (0..=MAX_GROUP_DEPTH).fold(
            json!({"circle": [0, 0, 1]}),
            |inner, _| json!({"group": [inner]}),
        );
        let mut deep_place = "content.shapes[0]".to_owned();
        for _ in 0..MAX_GROUP_DEPTH {
            deep_place.push_str(".group[0]");
        }
        for (shape, code, place) in [
            (
                json!({"circle": [0, 0, 1], "fill": "rouge"}),
                Code::BadContent,
                "content.shapes[0].fill".to_owned(),
            ),
            (
                json!({"group": [{"circle": [0, 0, 1]}, {"line": [0, 0, 1, 1], "stroke": "#12345"}]}),
                Code::BadContent,
                "content.shapes[0].group[1].stroke".to_owned(),
            ),
            (
                json!({"circle": [0, 0, 1], "radius": 2}),
                Code::BadContent,
                "content.shapes[0]` is a circle".to_owned(),
            ),
            (
                json!({"polygon": [[0, 0], [1, 0], [1, 1]], "arrow": "end"}),
                Code::BadContent,
                "takes no `arrow`".to_owned(),
            ),
            (
                json!({"circle": [0, 0, -1]}),
                Code::BadContent,
                "content.shapes[0].circle".to_owned(),
            ),
            (
                json!({"circle": [0, 0, 1_000_001]}),
                Code::BadContent,
                "content.shapes[0].circle".to_owned(),
            ),
            (
                json!({"line": [0, 0, 1, 1], "stroke_width": -1}),
                Code::BadContent,
                "content.shapes[0].stroke_width".to_owned(),
            ),
            (
                json!({"line": [0, 0, 1, 1], "opacity": 1.5}),
                Code::BadContent,
                "content.shapes[0].opacity".to_owned(),
            ),
            (
                json!({"polyline": [[0, 0]]}),
                Code::BadContent,
                "content.shapes[0].polyline".to_owned(),
            ),
            (
                json!({"polygon": [[0, 0], [1, 1]]}),
                Code::BadContent,
                "content.shapes[0].polygon".to_owned(),
            ),
            (
                json!({"polygon": [[0, 0], [2, 0], [0, 2], [2, 2]]}),
                Code::BadContent,
                "content.shapes[0].polygon".to_owned(),
            ),
            (
                json!({"rect": [0, 0, -1, 1]}),
                Code::BadContent,
                "content.shapes[0].rect".to_owned(),
            ),
            (
                json!({"rect": [0, 0, 1, 1], "radius": -2}),
                Code::BadContent,
                "content.shapes[0].radius".to_owned(),
            ),
            (
                json!({"arc": [0, 0, 1, 0, 361]}),
                Code::BadContent,
                "content.shapes[0].arc".to_owned(),
            ),
            (
                json!({"arc": [0, 0, 5, 0, 90], "inner": 5}),
                Code::BadContent,
                "content.shapes[0].inner".to_owned(),
            ),
            (
                json!({"curve": [[0, 0], [1, 1]]}),
                Code::BadContent,
                "content.shapes[0].curve".to_owned(),
            ),
            (
                json!({"text": "a\nb", "at": [0, 0]}),
                Code::BadContent,
                "content.shapes[0].text".to_owned(),
            ),
            (
                json!({"text": "a"}),
                Code::BadContent,
                "content.shapes[0]` is a text with no `at`".to_owned(),
            ),
            (
                json!({"text": "a", "at": [0, 0], "size": 0}),
                Code::BadContent,
                "content.shapes[0].size".to_owned(),
            ),
            // A text's patch is a colour as a fill is, and a text's alone.
            (
                json!({"text": "a", "at": [0, 0], "background": "#10101"}),
                Code::BadContent,
                "content.shapes[0].background".to_owned(),
            ),
            (
                json!({"rect": [0, 0, 1, 1], "background": "gray"}),
                Code::BadContent,
                "content.shapes[0]` is a rect, which takes no `background`".to_owned(),
            ),
            (
                json!({"text": "x".repeat(4_097), "at": [0, 0]}),
                Code::TooLarge,
                "content.shapes[0]".to_owned(),
            ),
            (
                json!({"circle": [0, 0, 1], "tip": "x".repeat(4_097)}),
                Code::TooLarge,
                "content.shapes[0]".to_owned(),
            ),
            (
                json!({"circle": [0, 0, 1], "id": "no spaces"}),
                Code::BadId,
                "content.shapes[0].id".to_owned(),
            ),
            (
                json!({"group": [{"circle": [0, 0, 1], "id": "a"}], "id": "a"}),
                Code::BadContent,
                "content.shapes[0].group[0].id".to_owned(),
            ),
            (
                json!({"group": [], "turn": 1e7}),
                Code::BadContent,
                "content.shapes[0].turn".to_owned(),
            ),
            (deep, Code::BadContent, deep_place),
        ] {
            let (found, message) = refused(shape.clone());
            assert_eq!(found, code, "{shape}: {message}");
            assert!(
                message.contains(&place),
                "{shape}: {message} does not name {place}"
            );
        }
        let polyline: Vec<[f64; 2]> = (0..=MAX_SHAPE_POINTS).map(|at| [at as f64, 0.0]).collect();
        let (code, message) = refused(json!({"polyline": polyline}));
        assert_eq!(code, Code::TooLarge, "{message}");
        assert!(message.contains("content.shapes[0]"), "{message}");
        for (view, size) in [
            (json!([0, 0, 0, 1]), Value::Null),
            (json!([0, 0, 1, 1e-7]), Value::Null),
            (json!([0, 0, 1, 1]), json!([10, -1])),
        ] {
            let mut wire = json!({"view": view, "shapes": []});
            if !size.is_null() {
                wire["size"] = size;
            }
            let failure = drawing(wire).check().unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(failure.message.contains("`content."), "{}", failure.message);
        }
        // A view just as small as it may be is taken.
        drawing(json!({"view": [0, 0, MIN_VIEW_SIDE, MIN_VIEW_SIDE], "shapes": []}))
            .check()
            .unwrap();
        // Groups just as deep as they may go, and ids given once each, are taken.
        let deepest = (0..MAX_GROUP_DEPTH).fold(
            json!({"circle": [0, 0, 1], "id": "c"}),
            |inner, depth| json!({"group": [inner], "id": format!("g{depth}")}),
        );
        of(deepest).check().unwrap();
    }

    #[test]
    fn a_drawing_past_its_caps_stops_reading_there_and_is_too_large() {
        let many = vec![json!({"circle": [0, 0, 1]}); MAX_DRAW_SHAPES + 1];
        let nested = json!([{"group": many.clone()}]);
        let points: Vec<Value> = (0..30)
            .map(|_| json!({"polyline": vec![[0, 0]; MAX_SHAPE_POINTS]}))
            .collect();
        for shapes in [json!(many), nested, json!(points)] {
            let error = serde_json::from_value::<Content>(
                json!({"kind": "draw", "view": [0, 0, 1, 1], "shapes": shapes}),
            )
            .unwrap_err();
            let failure = content_cap_failure(&error).unwrap_or_else(|| panic!("{error}"));
            assert_eq!(failure.code, Code::TooLarge, "{}", failure.message);
            let stored = json!({"view": [0, 0, 1, 1], "shapes": shapes}).to_string();
            assert_eq!(
                read_draw(stored.as_bytes()).unwrap_err().code,
                Code::TooLarge
            );
        }
        let at_cap = vec![json!({"circle": [0, 0, 1]}); MAX_DRAW_SHAPES];
        drawing(json!({"view": [0, 0, 1, 1], "shapes": at_cap}))
            .check()
            .unwrap();
        let unread = read_draw(b"{\"view\": [0, 0, 1, 1]}").unwrap_err();
        assert_eq!(unread.code, Code::BadContent, "{}", unread.message);
    }

    #[test]
    fn a_polygon_whose_edges_cross_or_fold_back_is_refused_and_collinear_and_repeated_points_are_not()
     {
        for crossing in [
            vec![[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]],
            // A point of one edge on another that is not next to it.
            vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [2.0, 0.0], [0.0, 4.0]],
            // Back along the edge it came by.
            vec![[0.0, 0.0], [4.0, 0.0], [2.0, 0.0], [2.0, 3.0]],
            // All on one line.
            vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]],
            vec![[1.0, 1.0], [1.0, 1.0], [1.0, 1.0]],
        ] {
            assert!(crosses(&crossing), "{crossing:?}");
        }
        for simple in [
            vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            // Concave: an arrow's notch.
            vec![[0.0, 0.0], [4.0, 2.0], [0.0, 4.0], [1.0, 2.0]],
            // Points in a line along an edge, and a point given twice, the last as the first too.
            vec![
                [0.0, 0.0],
                [2.0, 0.0],
                [4.0, 0.0],
                [4.0, 0.0],
                [4.0, 4.0],
                [0.0, 4.0],
                [0.0, 0.0],
            ],
        ] {
            assert!(!crosses(&simple), "{simple:?}");
            of(json!({"polygon": simple, "fill": "red"}))
                .check()
                .unwrap();
        }
    }
}
