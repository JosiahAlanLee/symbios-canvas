//! Tracks and transitions (canvas #50): properties that move with a clock, or ease to a new value.
//!
//! A board's document may give `tracks`, at most [`MAX_TRACKS`], each the keyframes of one property against one of
//! its clocks ([`Track`]): `[[beat, value], ...]`, at most [`MAX_TRACK_KEYS`] a track and [`MAX_BOARD_TRACK_KEYS`] a
//! board, in order and never decreasing, two keys at one beat making a jump there. Between two keys the value goes as
//! the track's [`Ease`] takes it, `linear` when not given; before the first key it is the first key's, after the last
//! the last key's ([`Track::sample`]). The position is the clock's as its loop wraps it, so a track loops with it.
//!
//! ```json
//! {"clock": "song", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]], [16, [640, 0]]]}
//! ```
//!
//! A track moves an item's live property (`shown`, `mark` and `enabled`, true or false; `title`, `caption`, `label`,
//! `text` and `markdown`, strings; and the clip edges, numbers from 0 to 1, so that a deck wipes a picture in), where
//! its kind takes it; a layout node's `shown`, and a `pages` node's `page`, a
//! number; or a drawing's shape, by its id: `shown`, `opacity`, `fill`, `stroke` and `stroke_width`, and a group's
//! `move`, `turn` and `scale` ([`Takes`]). Since canvas #56 it moves a scene's node by its id, given as `shape`:
//! `move`, `turn` and `scale`, a light's `strength` and `color`; and a scene's camera, as the scene item's own `yaw`,
//! `pitch`, `distance` and `target`, a point of three numbers ([`KeyValue::Triple`]). At most one track moves a
//! property, and a property a track moves has no live expression, and names no value of the board's state.
//!
//! A document may give `transitions` as well, at most [`MAX_TRANSITIONS`] ([`Transition`]): a `pages` node's `page`
//! slides, and an item's or a node's `shown` fades, over `secs`, at most [`MAX_TRANSITION_SECS`], as its ease takes
//! it, `in_out` when not given.
//!
//! [`track_problems`] checks both as a whole document has them, each problem at its place, such as
//! `tracks[3].keys[2]`, for the canvas and the command line alike.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Serialize, Serializer};

use crate::clock::{Clocks, MAX_BEATS, no_such_clock};
use crate::draw::MAX_NUMBER;
use crate::scene::{
    CameraField, LightKind, MAX_PITCH, MAX_SCENE_NUMBER, MAX_SCENE_SCALE, MIN_DISTANCE,
    MIN_SCENE_SCALE, NodeGeometry, SceneCamera, SceneNode,
};
use crate::{
    Code, Color, Failure, Id, Live, MAX_LABEL_BYTES, MAX_STATE_TEXT_BYTES, Node, Part, Problem,
    StateValue,
};

/// The most tracks one board's document gives. Past it, the document is refused with [`Code::TooLarge`], at
/// `tracks`.
pub const MAX_TRACKS: usize = 256;

/// The most keys one track gives. Past it, the document is refused with [`Code::TooLarge`], at the track's `keys`.
pub const MAX_TRACK_KEYS: usize = 1_000;

/// The most keys a board's tracks give together. Past it, the document is refused with [`Code::TooLarge`], at the
/// `keys` of the track that takes them past it.
pub const MAX_BOARD_TRACK_KEYS: usize = 10_000;

/// The most transitions one board's document gives. Past it, the document is refused with [`Code::TooLarge`], at
/// `transitions`.
pub const MAX_TRANSITIONS: usize = 256;

/// The longest a transition takes, in seconds.
pub const MAX_TRANSITION_SECS: f64 = 10.0;

/// How a value goes from one key to the next, or a transition from its start to its end: on the wire `step`,
/// `linear`, `in`, `out` or `in_out`, the last three cubic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    /// It holds the key's value until the next key: true or false and strings go so, and only so.
    Step,
    /// At an even pace.
    Linear,
    /// Slowly at first, cubic.
    In,
    /// Slowly at the end, cubic.
    Out,
    /// Slowly at both ends, cubic.
    InOut,
}

impl Ease {
    /// Every ease, in the order `describe` lists them.
    pub const ALL: [Self; 5] = [Self::Step, Self::Linear, Self::In, Self::Out, Self::InOut];

    /// Its name, as the wire writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Linear => "linear",
            Self::In => "in",
            Self::Out => "out",
            Self::InOut => "in_out",
        }
    }

    /// How far it has gone at `t` of the way from 0 to 1, itself from 0 to 1: `t` held to 0 to 1 first, and a step
    /// at 0 until the way ends.
    pub fn apply(self, t: f64) -> f64 {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        match self {
            Self::Step => {
                if t >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Linear => t,
            Self::In => t * t * t,
            Self::Out => 1.0 - (1.0 - t).powi(3),
            Self::InOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
        }
    }
}

/// A value of a key: true or false, a number, a point `[x, y]`, three numbers `[x, y, z]`, or a string, which a colour
/// is too.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyValue {
    /// True or false.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A point, or a scale of two numbers: `[x, y]`.
    Point([f64; 2]),
    /// Three numbers, `[x, y, z]`: a scene's point, a node's turn in degrees about x, y and z, or its scale along
    /// them (canvas #56).
    Triple([f64; 3]),
    /// A string: words, or a colour's name or `#rrggbb`.
    Text(String),
}

impl KeyValue {
    /// What it is, for a message: "true or false", "a number", "a point" or "a string".
    pub fn what(&self) -> &'static str {
        match self {
            Self::Bool(_) => "true or false",
            Self::Number(_) => "a number",
            Self::Point(_) => "a point [x, y]",
            Self::Triple(_) => "three numbers [x, y, z]",
            Self::Text(_) => "a string",
        }
    }

    /// Its two numbers, for a scale: a number both ways, or a point; none for anything else.
    pub fn pair(&self) -> Option<[f64; 2]> {
        match self {
            Self::Number(number) => Some([*number, *number]),
            Self::Point(point) => Some(*point),
            _ => None,
        }
    }
}

impl KeyValue {
    /// Its three numbers, for a scene's point or scale (canvas #56): a number all three ways, or three numbers; none
    /// for anything else.
    pub fn triple(&self) -> Option<[f64; 3]> {
        match self {
            Self::Number(number) => Some([*number; 3]),
            Self::Triple(triple) => Some(*triple),
            _ => None,
        }
    }
}

impl Serialize for KeyValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(number) => StateValue::Number(*number).serialize(serializer),
            Self::Point([x, y]) => {
                [StateValue::Number(*x), StateValue::Number(*y)].serialize(serializer)
            }
            Self::Triple(three) => three.map(StateValue::Number).serialize(serializer),
            Self::Text(text) => serializer.serialize_str(text),
        }
    }
}

impl<'de> Deserialize<'de> for KeyValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = KeyValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a key's value: true or false, a number, a point [x, y], three numbers [x, y, z], or a string",
                )
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<KeyValue, E> {
                Ok(KeyValue::Bool(value))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<KeyValue, E> {
                Ok(KeyValue::Number(value))
            }

            #[allow(clippy::cast_precision_loss)]
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<KeyValue, E> {
                Ok(KeyValue::Number(value as f64))
            }

            #[allow(clippy::cast_precision_loss)]
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<KeyValue, E> {
                Ok(KeyValue::Number(value as f64))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<KeyValue, E> {
                Ok(KeyValue::Text(value.to_owned()))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<KeyValue, E> {
                Ok(KeyValue::Text(value))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<KeyValue, A::Error> {
                let mut numbers = [0.0; 3];
                let mut count = 0;
                while let Some(number) = seq.next_element::<f64>()? {
                    if count == 3 {
                        return Err(de::Error::invalid_length(4, &self));
                    }
                    numbers[count] = number;
                    count += 1;
                }
                match count {
                    2 => Ok(KeyValue::Point([numbers[0], numbers[1]])),
                    3 => Ok(KeyValue::Triple(numbers)),
                    _ => Err(de::Error::invalid_length(count, &self)),
                }
            }
        }

        deserializer.deserialize_any(Read)
    }
}

/// One key of a track: a position of its clock, in beats, and the value the property has there. On the wire
/// `[beat, value]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    /// The position, in beats.
    pub beat: f64,
    /// The value there.
    pub value: KeyValue,
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut pair = serializer.serialize_tuple(2)?;
        pair.serialize_element(&StateValue::Number(self.beat))?;
        pair.serialize_element(&self.value)?;
        pair.end()
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (beat, value) = <(f64, KeyValue)>::deserialize(deserializer)?;
        Ok(Self { beat, value })
    }
}

/// The keyframes of one property against one of the board's clocks ([`Track::sample`]).
///
/// ```json
/// {"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [4, 1], [8, 2]], "ease": "step"}
/// ```
///
/// Its target is `item`, an item's id, with `shape`, optionally, the id of a shape in that item's drawing, or of a node
/// of its scene; or `node`, the id of a layout's node. What reads but breaks a rule is a problem of its document, at
/// its place ([`track_problems`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// The clock whose position it follows, which the document declares.
    pub clock: Id,
    /// The item it moves, or whose drawing's shape it moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Id>,
    /// The shape of the item's drawing it moves, or the node of its scene (canvas #56): a part of the item by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Id>,
    /// The layout's node it moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<Id>,
    /// The property it moves, one its target takes ([`Takes::of`]).
    pub property: String,
    /// Its keys, in order, 1 to [`MAX_TRACK_KEYS`].
    pub keys: Vec<Key>,
    /// How a value goes from one key to the next; `linear` when not given, and always `step` for true or false and
    /// strings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<Ease>,
}

/// What a track gives at a position ([`Track::sample`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sample<'a> {
    /// The value of one key.
    At(&'a KeyValue),
    /// Between two keys: the one before, the one after, and how far from the first to the second, eased, from 0 to 1.
    Between(&'a KeyValue, &'a KeyValue, f64),
}

impl Track {
    /// Its target, when it names one as its rules say: an item, a shape of an item's drawing, or a node.
    pub fn target(&self) -> Option<Target> {
        target_of(self.item.as_ref(), self.shape.as_ref(), self.node.as_ref())
    }

    /// Its ease: the one it gives, or `linear`; always `step` for a property of true or false or of strings, as
    /// `steps` says it is.
    pub fn ease_for(&self, steps: bool) -> Ease {
        if steps {
            Ease::Step
        } else {
            self.ease.unwrap_or(Ease::Linear)
        }
    }

    /// What it gives at `position`, its clock's position as its loop wraps it: the first key's value before the
    /// first key, the last key's at it and after it, and between two keys the way from the one to the next as its
    /// ease takes it; at two keys of one beat, the later. A step holds the key's value until the next. None for a
    /// track without keys.
    pub fn sample(&self, position: f64) -> Option<Sample<'_>> {
        let first = self.keys.first()?;
        let after = self.keys.partition_point(|key| key.beat <= position);
        if after == 0 {
            return Some(Sample::At(&first.value));
        }
        let before = &self.keys[after - 1];
        let Some(next) = self.keys.get(after) else {
            return Some(Sample::At(&before.value));
        };
        let steps = match before.value {
            KeyValue::Bool(_) => true,
            KeyValue::Text(_) => !self.colours(),
            _ => false,
        };
        let ease = self.ease_for(steps);
        if ease == Ease::Step {
            return Some(Sample::At(&before.value));
        }
        let span = next.beat - before.beat;
        let t = if span > 0.0 {
            (position - before.beat) / span
        } else {
            1.0
        };
        Some(Sample::Between(&before.value, &next.value, ease.apply(t)))
    }

    /// Whether it moves a colour: a shape's `fill` or `stroke`, or a light's `color`, whose strings go from key to key.
    fn colours(&self) -> bool {
        self.shape.is_some() && matches!(self.property.as_str(), "fill" | "stroke" | "color")
    }
}

/// What a track or a transition moves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    /// An item of the board.
    Item(Id),
    /// A shape of an item's drawing, or a node of its scene, by its id.
    Shape {
        /// The item.
        item: Id,
        /// The shape's id in its drawing, or the node's in its scene.
        shape: Id,
    },
    /// A node of the board's layout, by its id.
    Node(Id),
}

/// The target `item`, `shape` and `node` name: exactly one of `item` and `node`, and `shape` only with `item`.
fn target_of(item: Option<&Id>, shape: Option<&Id>, node: Option<&Id>) -> Option<Target> {
    match (item, shape, node) {
        (Some(item), None, None) => Some(Target::Item(item.clone())),
        (Some(item), Some(shape), None) => Some(Target::Shape {
            item: item.clone(),
            shape: shape.clone(),
        }),
        (None, None, Some(node)) => Some(Target::Node(node.clone())),
        _ => None,
    }
}

/// A property eased to its new value as the board's state, an action, a track or anything else changes it
/// ([`track_problems`]): a `pages` node's `page` slides, and an item's or a node's `shown` fades.
///
/// ```json
/// {"node": "deck", "property": "page", "secs": 0.4, "ease": "in_out"}
/// {"item": "note", "property": "shown", "secs": 0.25}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// The item whose `shown` it fades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Id>,
    /// A shape, which takes no transition: read so that the check tells it at its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Id>,
    /// The layout's node whose `shown` it fades, or whose `page` it slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<Id>,
    /// `page` or `shown`.
    pub property: String,
    /// How long it takes, in seconds of the system's clock: above 0, at most [`MAX_TRANSITION_SECS`].
    #[serde(serialize_with = "write_secs")]
    pub secs: f64,
    /// How it goes from its start to its end; `in_out` when not given, and never `step`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<Ease>,
}

/// Writes seconds as a value of a board's state is written: a whole number as one.
fn write_secs<S: Serializer>(secs: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    StateValue::Number(*secs).serialize(serializer)
}

impl Transition {
    /// Its target, when it names one as its rules say.
    pub fn target(&self) -> Option<Target> {
        target_of(self.item.as_ref(), self.shape.as_ref(), self.node.as_ref())
    }

    /// Its ease: the one it gives, or `in_out`.
    pub fn ease(&self) -> Ease {
        self.ease.unwrap_or(Ease::InOut)
    }
}

/// What a target is, which says the properties it takes ([`Takes::of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On<'a> {
    /// An item of this kind.
    Item(&'a str),
    /// A shape of a drawing, a group or not.
    Shape {
        /// Whether it is a group.
        group: bool,
    },
    /// A layout's node, a `pages` node or not.
    Node {
        /// Whether it is a `pages` node.
        pages: bool,
    },
    /// A node of a scene (canvas #56), a light or not, and a light that aims or not, which takes no `turn`.
    SceneNode {
        /// Whether it is a light.
        light: bool,
        /// Whether it is a light that aims at a point, its `aim` turning it, or a point light, which shines every way.
        aims: bool,
    },
}

/// The properties a shape takes, in the order `describe` lists them.
pub const SHAPE_PROPERTIES: [&str; 5] = ["shown", "opacity", "fill", "stroke", "stroke_width"];

/// The properties a group takes besides a shape's.
pub const GROUP_PROPERTIES: [&str; 3] = ["move", "turn", "scale"];

/// The properties every node of a scene takes (canvas #56); a light that aims takes no `turn`, as its `aim` turns it.
pub const SCENE_NODE_PROPERTIES: [&str; 3] = ["move", "turn", "scale"];

/// The properties a light of a scene takes besides a node's.
pub const LIGHT_PROPERTIES: [&str; 2] = ["strength", "color"];

/// The properties of a scene's camera, which a scene item takes besides its live properties (canvas #56).
pub const CAMERA_PROPERTIES: [&str; 4] = ["yaw", "pitch", "distance", "target"];

/// What a property a track moves takes, as each key's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Takes {
    /// True or false.
    Bool,
    /// A string of at most this many bytes.
    Text(usize),
    /// A number from the first to the second.
    Number(f64, f64),
    /// A point `[x, y]`, each at most [`MAX_NUMBER`] in magnitude.
    Point,
    /// A colour's name or `#rrggbb`.
    Colour,
    /// A scale: a number, or `[sx, sy]`, each at most [`MAX_NUMBER`] in magnitude.
    Scale,
    /// Three numbers `[x, y, z]`, each at most [`MAX_SCENE_NUMBER`] in magnitude: a scene's point (canvas #56).
    Triple,
    /// A node's turn in degrees: a number about y, or `[x, y, z]`, each at most [`MAX_SCENE_NUMBER`] in magnitude.
    Turn,
    /// A node's scale: a number, or `[sx, sy, sz]`, each [`MIN_SCENE_SCALE`] to [`MAX_SCENE_SCALE`] in magnitude.
    Scale3,
}

impl Takes {
    /// What the property `property` of a target that is `on` takes; none for a property the target lacks.
    pub fn of(on: On<'_>, property: &str) -> Option<Self> {
        match on {
            On::Item("scene") if CAMERA_PROPERTIES.contains(&property) => Some(match property {
                "yaw" => Self::Number(-MAX_SCENE_NUMBER, MAX_SCENE_NUMBER),
                "pitch" => Self::Number(-MAX_PITCH, MAX_PITCH),
                "distance" => Self::Number(MIN_DISTANCE, MAX_SCENE_NUMBER),
                _ => Self::Triple,
            }),
            On::Item(kind) => Live::of_kind(kind)
                .contains(&property)
                .then(|| item_takes(property)),
            On::SceneNode { light, aims } => match property {
                "move" => Some(Self::Triple),
                "turn" if !aims => Some(Self::Turn),
                "scale" => Some(Self::Scale3),
                "strength" if light => Some(Self::Number(0.0, MAX_SCENE_NUMBER)),
                "color" if light => Some(Self::Colour),
                _ => None,
            },
            On::Node { pages } => match property {
                "shown" => Some(Self::Bool),
                "page" if pages => Some(Self::Number(-MAX_NUMBER, MAX_NUMBER)),
                _ => None,
            },
            On::Shape { group } => match property {
                "shown" => Some(Self::Bool),
                "opacity" => Some(Self::Number(0.0, 1.0)),
                "fill" | "stroke" => Some(Self::Colour),
                "stroke_width" => Some(Self::Number(0.0, MAX_NUMBER)),
                "move" if group => Some(Self::Point),
                "turn" if group => Some(Self::Number(-MAX_NUMBER, MAX_NUMBER)),
                "scale" if group => Some(Self::Scale),
                _ => None,
            },
        }
    }

    /// The properties a target that is `on` takes, in their order.
    pub fn properties(on: On<'_>) -> Vec<&'static str> {
        match on {
            On::Item("scene") => {
                let mut all = Live::of_kind("scene");
                all.extend(CAMERA_PROPERTIES);
                all
            }
            On::Item(kind) => Live::of_kind(kind),
            On::SceneNode { light, aims } => {
                let mut all: Vec<&str> = SCENE_NODE_PROPERTIES
                    .into_iter()
                    .filter(|property| !(aims && *property == "turn"))
                    .collect();
                if light {
                    all.extend(LIGHT_PROPERTIES);
                }
                all
            }
            On::Node { pages: false } => vec!["shown"],
            On::Node { pages: true } => vec!["shown", "page"],
            On::Shape { group } => {
                let mut all = SHAPE_PROPERTIES.to_vec();
                if group {
                    all.extend(GROUP_PROPERTIES);
                }
                all
            }
        }
    }

    /// Whether its values only step: true or false, and strings.
    pub fn steps(self) -> bool {
        matches!(self, Self::Bool | Self::Text(_))
    }

    /// What it takes, for a message.
    fn said(self) -> String {
        match self {
            Self::Bool => "true or false".to_owned(),
            Self::Text(cap) => format!("a string of at most {cap} bytes"),
            Self::Number(least, most) => format!("a number from {least} to {most}"),
            Self::Point => format!("a point [x, y], each at most {MAX_NUMBER} in magnitude"),
            Self::Colour => "a colour: a name such as \"blue\", or \"#rrggbb\"".to_owned(),
            Self::Scale => format!("a number or [sx, sy], each at most {MAX_NUMBER} in magnitude"),
            Self::Triple => {
                format!("three numbers [x, y, z], each at most {MAX_SCENE_NUMBER} in magnitude")
            }
            Self::Turn => format!(
                "degrees, a number about y or [x, y, z], each at most {MAX_SCENE_NUMBER} in magnitude"
            ),
            Self::Scale3 => format!(
                "a number or [sx, sy, sz], each {MIN_SCENE_SCALE:e} to {MAX_SCENE_SCALE:e} in magnitude"
            ),
        }
    }

    /// Whether `value` is one it takes: the failure otherwise, [`Code::TooLarge`] for a string past its cap and
    /// [`Code::BadDocument`] for anything else.
    pub fn check(self, value: &KeyValue) -> Result<(), Failure> {
        let within = |number: f64, least: f64, most: f64| {
            number.is_finite() && (least..=most).contains(&number)
        };
        let fits = match (self, value) {
            (Self::Bool, KeyValue::Bool(_)) => true,
            (Self::Text(cap), KeyValue::Text(text)) => {
                if text.len() > cap {
                    return Err(Failure::new(
                        Code::TooLarge,
                        format!(
                            "the key's string holds {} bytes, past the {cap} its property takes",
                            text.len()
                        ),
                        "give the property shorter words",
                    ));
                }
                true
            }
            (Self::Number(least, most), KeyValue::Number(number)) => within(*number, least, most),
            (Self::Point, KeyValue::Point(point)) => {
                point.iter().all(|n| within(*n, -MAX_NUMBER, MAX_NUMBER))
            }
            (Self::Colour, KeyValue::Text(text)) => Color::parse(text).is_some(),
            (Self::Scale, KeyValue::Number(number)) => within(*number, -MAX_NUMBER, MAX_NUMBER),
            (Self::Scale, KeyValue::Point(point)) => {
                point.iter().all(|n| within(*n, -MAX_NUMBER, MAX_NUMBER))
            }
            (Self::Triple | Self::Turn, KeyValue::Triple(three)) => three
                .iter()
                .all(|n| within(*n, -MAX_SCENE_NUMBER, MAX_SCENE_NUMBER)),
            (Self::Turn, KeyValue::Number(number)) => {
                within(*number, -MAX_SCENE_NUMBER, MAX_SCENE_NUMBER)
            }
            (Self::Scale3, KeyValue::Number(number)) => {
                within(number.abs(), MIN_SCENE_SCALE, MAX_SCENE_SCALE)
            }
            (Self::Scale3, KeyValue::Triple(three)) => three
                .iter()
                .all(|n| within(n.abs(), MIN_SCENE_SCALE, MAX_SCENE_SCALE)),
            _ => false,
        };
        if fits {
            return Ok(());
        }
        Err(Failure::new(
            Code::BadDocument,
            format!(
                "the key's value is {}, and its property takes {}",
                said_value(value),
                self.said()
            ),
            "give each key [beat, value] with a value of the property's type",
        ))
    }
}

/// A key's value as a message says it.
fn said_value(value: &KeyValue) -> String {
    match value {
        KeyValue::Number(number) => format!("the number {number}"),
        KeyValue::Point([x, y]) => format!("the point [{x}, {y}]"),
        KeyValue::Triple([x, y, z]) => format!("the numbers [{x}, {y}, {z}]"),
        KeyValue::Text(text) if text.len() <= 40 => format!("the string {text:?}"),
        other => other.what().to_owned(),
    }
}

/// What an item's live property `property` takes: true or false for `shown`, `enabled` and `mark`; a number from 0 to
/// 1 for a clip edge, which goes from key to key as the track's ease takes it; a string of at most [`MAX_LABEL_BYTES`]
/// for a title, a caption and a label, and of at most [`MAX_STATE_TEXT_BYTES`] for a text and a Markdown.
fn item_takes(property: &str) -> Takes {
    match property {
        "shown" | "enabled" | "mark" => Takes::Bool,
        "clip_left" | "clip_top" | "clip_right" | "clip_bottom" => Takes::Number(0.0, 1.0),
        "title" | "caption" | "label" => Takes::Text(MAX_LABEL_BYTES),
        _ => Takes::Text(MAX_STATE_TEXT_BYTES),
    }
}

/// A document's tracks or transitions as a check takes them: how many the document gives, and each that reads, with
/// its place among them. The canvas reads them all with the call; the command line reads each on its own, and one that
/// does not read is a problem of its own, which leaves the places of the rest as written.
#[derive(Debug, Clone)]
pub struct Listed<'t, T> {
    /// How many the document gives, those that do not read counted.
    pub given: usize,
    /// Each that reads, with its index among those given.
    pub read: Vec<(usize, &'t T)>,
}

impl<'t, T> Listed<'t, T> {
    /// Every one of `list`, each at its index.
    pub fn all(list: &'t [T]) -> Self {
        Self {
            given: list.len(),
            read: list.iter().enumerate().collect(),
        }
    }
}

/// What a document's checks know of a scene item, for the tracks that move its nodes and its camera (canvas #56): its
/// nodes, and its camera when it gives one.
#[derive(Debug, Clone, Copy)]
pub struct SceneOf<'a> {
    /// Its nodes.
    pub nodes: &'a [SceneNode],
    /// Its camera.
    pub camera: Option<&'a SceneCamera>,
}

/// What a document's checks know of one of its items, for its tracks and transitions ([`track_problems`]).
#[derive(Debug, Clone, Copy)]
pub enum Found<'a> {
    /// The document has no item of the id.
    Missing,
    /// It has one, with a problem of its own, which says enough: a track that names it is not checked further.
    Unread,
    /// It has one.
    Item {
        /// Its kind.
        kind: &'a str,
        /// Its live properties.
        live: &'a Live,
        /// For a drawing, the id of each of its shapes, with whether it is a group; none when the side that checks
        /// does not have the drawing, as the command line lacks one named by its hash.
        shapes: Option<&'a HashMap<Id, bool>>,
        /// For a scene, its nodes and its camera (canvas #56); none for any other item.
        scene: Option<SceneOf<'a>>,
    },
}

/// The part of a scene a track moves, for whether the property it moves names a value of the board's state: a node,
/// or the scene's camera, when it gives one.
#[derive(Debug, Clone, Copy)]
enum ScenePart<'a> {
    /// A node of the scene.
    Node(&'a SceneNode),
    /// The scene's camera, when it gives one.
    Camera(Option<&'a SceneCamera>),
}

impl ScenePart<'_> {
    /// Whether the field `property` moves names a value of the board's state: a node's `move`, `turn`, `scale` or
    /// `strength` component, or a camera's field, any element of `target`.
    fn names(self, property: &str) -> bool {
        match self {
            Self::Node(node) => node.names(property),
            Self::Camera(camera) => {
                let fields: &[CameraField] = match property {
                    "yaw" => &[CameraField::Yaw],
                    "pitch" => &[CameraField::Pitch],
                    "distance" => &[CameraField::Distance],
                    "target" => &[
                        CameraField::Target(0),
                        CameraField::Target(1),
                        CameraField::Target(2),
                    ],
                    _ => &[],
                };
                camera.is_some_and(|camera| {
                    fields.iter().any(|field| {
                        camera
                            .value(*field)
                            .and_then(|value| value.name())
                            .is_some()
                    })
                })
            }
        }
    }
}

/// What a problem of a track or a transition has to say of its target: the problem, and the place in it.
type TargetProblem = (&'static str, Failure);

/// What a target is as the document has it: what it is, the item's live properties, and the part of a scene it moves.
type Targeted<'a> = (On<'a>, Option<&'a Live>, Option<ScenePart<'a>>);

/// What a target is, as the document has it, or the problem of it, at its place: `item`, `shape` or `node`. A scene's
/// node is found by its id among the scene's nodes, its groups' included.
fn find_target<'a>(
    target: &Target,
    items: &impl Fn(&Id) -> Found<'a>,
    layout: Option<&Node>,
) -> Result<Option<Targeted<'a>>, TargetProblem> {
    match target {
        Target::Item(item) | Target::Shape { item, .. } => match items(item) {
            Found::Missing => Err((
                "item",
                Failure::new(
                    Code::NoSuchItem,
                    format!("the document has no item `{item}`"),
                    "name an item of the document's `items`",
                ),
            )),
            Found::Unread => Ok(None),
            Found::Item {
                kind,
                live,
                shapes,
                scene,
            } => match target {
                Target::Shape { shape, .. } if kind == "scene" => {
                    let Some(scene) = scene else {
                        return Ok(None);
                    };
                    let mut found = None;
                    crate::scene::walk_nodes(scene.nodes, &mut |node| {
                        if found.is_none() && node.id.as_ref() == Some(shape) {
                            found = Some(node);
                        }
                    });
                    let Some(node) = found else {
                        return Err((
                            "shape",
                            Failure::new(
                                Code::BadDocument,
                                format!(
                                    "the scene of the item `{item}` has no node of the id `{shape}`"
                                ),
                                "give the node an `id` in the scene, or name one it has",
                            ),
                        ));
                    };
                    let light = matches!(node.geometry, NodeGeometry::Light(_));
                    let aims = light
                        && (node.aim.is_some()
                            || node.geometry == NodeGeometry::Light(LightKind::Point));
                    Ok(Some((
                        On::SceneNode { light, aims },
                        None,
                        Some(ScenePart::Node(node)),
                    )))
                }
                Target::Shape { shape, .. } => {
                    if kind != "draw" {
                        return Err((
                            "shape",
                            Failure::new(
                                Code::BadContent,
                                format!(
                                    "the item `{item}` is a {kind} item, and only a drawing has shapes and only a \
                                     scene nodes"
                                ),
                                "leave `shape` out to move the item's own property, or name a drawing's shape or a \
                                 scene's node",
                            ),
                        ));
                    }
                    match shapes {
                        None => Ok(None),
                        Some(shapes) => match shapes.get(shape) {
                            Some(group) => Ok(Some((On::Shape { group: *group }, None, None))),
                            None => Err((
                                "shape",
                                Failure::new(
                                    Code::BadDocument,
                                    format!(
                                        "the drawing of the item `{item}` has no shape of the id `{shape}`"
                                    ),
                                    "give the shape an `id` in the drawing, or name one it has",
                                ),
                            )),
                        },
                    }
                }
                _ => Ok(Some((
                    On::Item(kind),
                    Some(live),
                    scene.map(|scene| ScenePart::Camera(scene.camera)),
                ))),
            },
        },
        Target::Node(node) => match layout.and_then(|layout| layout.with_id(node)) {
            Some(found) => Ok(Some((
                On::Node {
                    pages: matches!(found.part, Part::Pages { .. }),
                },
                None,
                None,
            ))),
            None => Err((
                "node",
                Failure::new(
                    Code::BadDocument,
                    format!("the document's layout has no node of the id `{node}`"),
                    "give the node an `id` in the layout, such as {\"pages\": [...], \"page\": \"slide\", \"id\": \
                     \"deck\"}, or name one it has",
                ),
            )),
        },
    }
}

/// The failure of a track or a transition that names no target as the rules say.
fn no_target(what: &str) -> Failure {
    Failure::new(
        Code::BadDocument,
        format!(
            "a {what} names `item`, with `shape` or not, or `node`, and this one names neither or both"
        ),
        "give `item`, an item's id, with `shape`, a shape of its drawing, or `node`, a layout node's id",
    )
}

/// The failure of a property its target lacks, which is that of a live property an item's kind lacks.
fn lacks(on: On<'_>, property: &str) -> Failure {
    let what = match on {
        On::Item(kind) => format!("a {kind} item"),
        On::Shape { group: true } => "a group".to_owned(),
        On::Shape { group: false } => "a shape that is no group".to_owned(),
        On::Node { pages: true } => "a pages node".to_owned(),
        On::Node { pages: false } => "a node that is not a pages node".to_owned(),
        On::SceneNode {
            light: true,
            aims: true,
        } => "a light that aims, or a point light,".to_owned(),
        On::SceneNode { light: true, .. } => "a light of a scene".to_owned(),
        On::SceneNode { .. } => "a node of a scene that is no light".to_owned(),
    };
    Failure::new(
        Code::BadContent,
        format!(
            "{what} has no property `{property}` a track moves; its properties are {}",
            Takes::properties(on).join(", ")
        ),
        "name a property the target has; `canvas kinds` lists them in `targets`",
    )
}

/// Every problem of a document's tracks and transitions, each at its place, such as `tracks[3].keys[2]`, in the
/// document's order: at most [`MAX_TRACKS`] tracks, past which none is checked, at `tracks`; each track's target,
/// `item` with `shape` or not, or `node`, at the track; its clock, which `clocks` must declare,
/// [`Code::NoSuchClock`] at `.clock`; its item, which `items` must find, [`Code::NoSuchItem`] at `.item`; its shape,
/// which the item's drawing must have, and its node, which `layout` must have, [`Code::BadDocument`] at `.shape` and
/// `.node`; its property, which the target must take, [`Code::BadContent`] at `.property`, and which no live expression
/// of the target and no track before it moves, [`Code::BadDocument`] there or at the track; its keys, 1 to
/// [`MAX_TRACK_KEYS`], [`MAX_BOARD_TRACK_KEYS`] a board, [`Code::TooLarge`] at `.keys` past them, the first key that
/// breaks a rule at `.keys[<index>]`: a beat out of range or before the one before it, a value of another type, a
/// number out of range, [`Code::BadDocument`], and a string past its cap, [`Code::TooLarge`]; and its ease, never
/// other than `step` for true or false and strings, at `.ease`. Then the transitions alike, at most
/// [`MAX_TRANSITIONS`]: each one's target, a property `page` of a `pages` node or `shown` of an item or a node,
/// [`Code::BadContent`] at `.property` otherwise, `secs` above 0 and at most [`MAX_TRANSITION_SECS`] and an ease other
/// than `step`, [`Code::BadDocument`] at `.secs` and `.ease`, and one transition a property, at the transition.
///
/// `items` says what the document has of an item ([`Found`]). The canvas and the command line check a document with
/// it after [`clock_use_problems`](crate::clock_use_problems).
pub fn track_problems<'a>(
    tracks: Listed<'_, Track>,
    transitions: Listed<'_, Transition>,
    clocks: &Clocks,
    items: impl Fn(&Id) -> Found<'a>,
    layout: Option<&Node>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    if tracks.given > MAX_TRACKS {
        problems.push(Problem::new(
            "tracks",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the document gives {} tracks, past the {MAX_TRACKS} a board has",
                    tracks.given
                ),
                "move fewer properties on one board: one track moves a group of shapes together",
            ),
        ));
    } else {
        let mut moved = HashSet::new();
        let mut keys_so_far = 0;
        for (index, track) in tracks.read {
            let at = format!("tracks[{index}]");
            let item = track.item.as_ref();
            let mut problem = |place: &str, failure: Failure| {
                problems.push(Problem::new(format!("{at}{place}"), item, failure))
            };
            let Some(target) = track.target() else {
                problem("", no_target("track"));
                continue;
            };
            if !clocks.has(&track.clock) {
                problem(".clock", no_such_clock("the track", &track.clock));
            }
            let (on, live, part) = match find_target(&target, &items, layout) {
                Err((place, failure)) => {
                    problem(&format!(".{place}"), failure);
                    continue;
                }
                Ok(None) => continue,
                Ok(Some(found)) => found,
            };
            let Some(takes) = Takes::of(on, &track.property) else {
                problem(".property", lacks(on, &track.property));
                continue;
            };
            let live_given = match (&target, live) {
                (Target::Item(_), Some(live)) => live
                    .given()
                    .iter()
                    .any(|(given, _)| *given == track.property),
                (Target::Node(node), _) => {
                    track.property == "shown"
                        && layout
                            .and_then(|layout| layout.with_id(node))
                            .is_some_and(|node| node.live.shown.is_some())
                }
                _ => false,
            };
            if part.is_some_and(|part| part.names(&track.property)) {
                problem(
                    ".property",
                    Failure::new(
                        Code::BadDocument,
                        format!(
                            "the field `{}` names a value of the board's state, and a field a track moves names none",
                            track.property
                        ),
                        "give the field numbers, where the track takes over from, or leave the track out and move \
                         the value",
                    ),
                );
                continue;
            }
            if live_given {
                problem(
                    ".property",
                    Failure::new(
                        Code::BadDocument,
                        format!(
                            "the property `{}` follows a live expression, and a property a track moves has none",
                            track.property
                        ),
                        "leave the property out of `live`, or leave the track out",
                    ),
                );
                continue;
            }
            if !moved.insert((target, track.property.clone())) {
                problem(
                    "",
                    Failure::new(
                        Code::BadDocument,
                        format!(
                            "a track before this one moves the property `{}` of its target",
                            track.property
                        ),
                        "give each property one track, with every key it moves through",
                    ),
                );
                continue;
            }
            if let Some((place, failure)) = keys_problem(track, takes, &mut keys_so_far) {
                problem(&place, failure);
            }
            if let Some(ease) = track.ease
                && ease != Ease::Step
                && takes.steps()
            {
                problem(
                    ".ease",
                    Failure::new(
                        Code::BadDocument,
                        format!(
                            "the property `{}` is {}, which goes from key to key in steps, and the track's ease is `{}`",
                            track.property,
                            takes.said(),
                            ease.name()
                        ),
                        "leave `ease` out, or give \"step\"",
                    ),
                );
            }
        }
    }
    problems.extend(transition_problems(transitions, &items, layout));
    problems
}

/// The first problem of a track's keys, with its place in the track, counting them into `so_far`, the keys of the
/// tracks before it: none, or past [`MAX_TRACK_KEYS`], or past [`MAX_BOARD_TRACK_KEYS`] with those before, at `.keys`;
/// a key whose beat is out of range or before the one before it, or whose value `takes` refuses, at `.keys[<index>]`.
fn keys_problem(track: &Track, takes: Takes, so_far: &mut usize) -> Option<(String, Failure)> {
    let count = track.keys.len();
    if count == 0 {
        return Some((
            ".keys".to_owned(),
            Failure::new(
                Code::BadDocument,
                "the track has no keys",
                "give it one key or more, each [beat, value], such as [[0, 0], [4, 1]]",
            ),
        ));
    }
    if count > MAX_TRACK_KEYS {
        return Some((
            ".keys".to_owned(),
            Failure::new(
                Code::TooLarge,
                format!("the track has {count} keys, past the {MAX_TRACK_KEYS} a track has"),
                "give fewer keys: between two keys the ease takes the value along",
            ),
        ));
    }
    *so_far += count;
    if *so_far > MAX_BOARD_TRACK_KEYS && *so_far - count <= MAX_BOARD_TRACK_KEYS {
        return Some((
            ".keys".to_owned(),
            Failure::new(
                Code::TooLarge,
                format!(
                    "the board's tracks have {} keys with this one's, past the {MAX_BOARD_TRACK_KEYS} a board's tracks \
                     have together",
                    *so_far
                ),
                "give fewer keys: between two keys the ease takes the value along",
            ),
        ));
    }
    let mut before = f64::NEG_INFINITY;
    for (index, key) in track.keys.iter().enumerate() {
        let place = format!(".keys[{index}]");
        if !(key.beat.is_finite() && key.beat.abs() <= MAX_BEATS) {
            return Some((
                place,
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "a key's beat is a position within {MAX_BEATS} either side of 0, and this one is {}",
                        key.beat
                    ),
                    "give each key [beat, value], its beat a position of the track's clock",
                ),
            ));
        }
        if key.beat < before {
            return Some((
                place,
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "the key at {} comes after one at {before}, and keys go in order",
                        key.beat
                    ),
                    "give the keys in the order of their beats; two keys at one beat make a jump there",
                ),
            ));
        }
        before = key.beat;
        if let Err(failure) = takes.check(&key.value) {
            return Some((place, failure));
        }
    }
    None
}

/// Every problem of a document's transitions, each at its place, as [`track_problems`] says.
fn transition_problems<'a>(
    transitions: Listed<'_, Transition>,
    items: &impl Fn(&Id) -> Found<'a>,
    layout: Option<&Node>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    if transitions.given > MAX_TRANSITIONS {
        problems.push(Problem::new(
            "transitions",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the document gives {} transitions, past the {MAX_TRANSITIONS} a board has",
                    transitions.given
                ),
                "ease fewer properties: a node's transition eases every item in it",
            ),
        ));
        return problems;
    }
    let mut eased = HashSet::new();
    for (index, transition) in transitions.read {
        let at = format!("transitions[{index}]");
        let item = transition.item.as_ref();
        let mut problem = |place: &str, failure: Failure| {
            problems.push(Problem::new(format!("{at}{place}"), item, failure))
        };
        let Some(target) = transition.target() else {
            problem("", no_target("transition"));
            continue;
        };
        if matches!(target, Target::Shape { .. }) {
            problem(
                ".shape",
                Failure::new(
                    Code::BadContent,
                    "a transition eases an item's or a node's `shown`, or a pages node's `page`, and not a shape's",
                    "leave `shape` out; a track moves a shape",
                ),
            );
            continue;
        }
        let on = match find_target(&target, items, layout) {
            Err((place, failure)) => {
                problem(&format!(".{place}"), failure);
                continue;
            }
            Ok(None) => None,
            Ok(Some((on, ..))) => Some(on),
        };
        let takes = match (on, transition.property.as_str()) {
            (_, "shown") | (Some(On::Node { pages: true }), "page") => true,
            (None, "page") => matches!(target, Target::Node(_)),
            _ => false,
        };
        if !takes {
            problem(
                ".property",
                Failure::new(
                    Code::BadContent,
                    format!(
                        "a transition eases `shown`, of an item or a node, or `page`, of a pages node, and this one \
                         names `{}`",
                        transition.property
                    ),
                    "ease `shown` to fade it, or a pages node's `page` to slide it",
                ),
            );
            continue;
        }
        let secs = transition.secs;
        if !(secs.is_finite() && secs > 0.0 && secs <= MAX_TRANSITION_SECS) {
            problem(
                ".secs",
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "a transition takes above 0 and at most {MAX_TRANSITION_SECS} seconds, and this one {secs}"
                    ),
                    "give `secs` such as 0.4",
                ),
            );
        }
        if transition.ease == Some(Ease::Step) {
            problem(
                ".ease",
                Failure::new(
                    Code::BadDocument,
                    "a transition eases its property, and `step` would jump",
                    "give `linear`, `in`, `out` or `in_out`, or leave `ease` out for `in_out`",
                ),
            );
        }
        if !eased.insert((target, transition.property.clone())) {
            problem(
                "",
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "a transition before this one eases the property `{}` of its target",
                        transition.property
                    ),
                    "give each property one transition",
                ),
            );
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn tracks(wire: serde_json::Value) -> Vec<Track> {
        let read: Vec<Track> =
            serde_json::from_value(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            wire,
            "reads back as written"
        );
        read
    }

    fn transitions(wire: serde_json::Value) -> Vec<Transition> {
        let read: Vec<Transition> =
            serde_json::from_value(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            wire,
            "reads back as written"
        );
        read
    }

    /// A board's items as the checks see them: a drawing `bars` with a group `playhead` and a line `bar`, a text
    /// `words` with a live `title`, a button `go`, and a Markdown `notes`; and a layout with a pages node `deck` and
    /// a row `tools` whose `shown` is live.
    struct Board {
        live: Live,
        titled: Live,
        shapes: HashMap<Id, bool>,
        layout: Node,
        /// The nodes and the camera of a scene `view` (canvas #56).
        nodes: Vec<SceneNode>,
        camera: SceneCamera,
    }

    impl Board {
        fn new() -> Self {
            Self {
                live: Live::default(),
                titled: serde_json::from_value(json!({"title": "live"})).unwrap(),
                shapes: HashMap::from([(id("playhead"), true), (id("bar"), false)]),
                layout: serde_json::from_value(json!({"column": [
                    {"pages": [{"item": "words"}, {"item": "notes"}], "page": "slide", "id": "deck"},
                    {"row": [{"item": "go"}], "id": "tools", "live": {"shown": true}},
                    {"row": [{"item": "bars"}], "id": "plain"}
                ]}))
                .unwrap(),
                nodes: serde_json::from_value(json!([
                    {"box": [1, 1, 1], "id": "crate"},
                    {"light": "sun", "id": "sun", "aim": [0, 0, 0], "move": [1, 2, 3]},
                    {"light": "point", "id": "lamp", "strength": "glow"},
                    {"light": "spot", "id": "spot"},
                    {"group": [{"sphere": 0.5, "id": "ball"}], "id": "rig", "move": ["x", "y", "z"]}
                ]))
                .unwrap(),
                camera: serde_json::from_value(json!({"yaw": "yaw", "target": [0, "high", 0]})).unwrap(),
            }
        }

        fn items<'s>(&'s self) -> impl Fn(&Id) -> Found<'s> + 's {
            move |item| match item.as_str() {
                "bars" => Found::Item {
                    kind: "draw",
                    live: &self.live,
                    shapes: Some(&self.shapes),
                    scene: None,
                },
                "words" => Found::Item {
                    kind: "text",
                    live: &self.titled,
                    shapes: None,
                    scene: None,
                },
                "go" => Found::Item {
                    kind: "button",
                    live: &self.live,
                    shapes: None,
                    scene: None,
                },
                "notes" => Found::Item {
                    kind: "markdown",
                    live: &self.live,
                    shapes: None,
                    scene: None,
                },
                "view" => Found::Item {
                    kind: "scene",
                    live: &self.live,
                    shapes: None,
                    scene: Some(SceneOf {
                        nodes: &self.nodes,
                        camera: Some(&self.camera),
                    }),
                },
                "broken" => Found::Unread,
                _ => Found::Missing,
            }
        }

        fn problems(&self, tracks: &[Track], transitions: &[Transition]) -> Vec<(String, Code)> {
            let clocks: Clocks = serde_json::from_value(json!({"song": {"tempo": 120}})).unwrap();
            track_problems(
                Listed::all(tracks),
                Listed::all(transitions),
                &clocks,
                self.items(),
                Some(&self.layout),
            )
            .into_iter()
            .map(|problem| (problem.at, problem.code))
            .collect()
        }
    }

    fn at(place: &str, code: Code) -> (String, Code) {
        (place.to_owned(), code)
    }

    fn track(wire: serde_json::Value) -> Track {
        serde_json::from_value(wire).unwrap()
    }

    #[test]
    fn tracks_and_transitions_read_back_as_they_were_written() {
        tracks(json!([
            {"clock": "song", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]], [16, [640, 0]]]},
            {"clock": "song", "item": "bars", "shape": "bar", "property": "fill", "keys": [[0, "red"], [2.5, "#00ff80"]], "ease": "in_out"},
            {"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [4, 1], [4, 2]], "ease": "step"},
            {"clock": "song", "item": "words", "property": "text", "keys": [[0, "one"], [1, "two"]]},
            {"clock": "song", "item": "go", "property": "enabled", "keys": [[0, true], [1, false]], "ease": "step"},
            {"clock": "song", "item": "bars", "shape": "playhead", "property": "scale", "keys": [[0, 1], [1, [2, 0.5]]], "ease": "out"}
        ]));
        transitions(json!([
            {"node": "deck", "property": "page", "secs": 0.4, "ease": "in_out"},
            {"item": "words", "property": "shown", "secs": 1}
        ]));
        assert!(
            serde_json::from_value::<Track>(
                json!({"clock": "song", "item": "x", "property": "shown", "keys": [], "speed": 2})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<Track>(
                json!({"clock": "song", "item": "x", "property": "shown", "keys": [[0, null]]})
            )
            .is_err()
        );
        assert!(serde_json::from_value::<Track>(json!({"clock": "song", "item": "x", "property": "shown", "keys": [], "ease": "bounce"})).is_err());
    }

    #[test]
    fn a_track_gives_its_first_key_before_it_its_last_after_it_and_eases_between() {
        let linear = track(
            json!({"clock": "c", "item": "i", "property": "x", "keys": [[2, 10], [4, 20], [4, 30], [6, 50]]}),
        );
        let value = |track: &Track, at: f64| match track.sample(at).unwrap() {
            Sample::At(KeyValue::Number(number)) => *number,
            Sample::Between(KeyValue::Number(a), KeyValue::Number(b), t) => a + (b - a) * t,
            other => panic!("{other:?}"),
        };
        assert_eq!(value(&linear, 0.0), 10.0, "the first key's before it");
        assert_eq!(value(&linear, 2.0), 10.0);
        assert_eq!(value(&linear, 3.0), 15.0, "halfway, linear");
        assert_eq!(value(&linear, 4.0), 30.0, "at a jump, the later key's");
        assert_eq!(value(&linear, 5.0), 40.0);
        assert_eq!(value(&linear, 6.0), 50.0);
        assert_eq!(value(&linear, 99.0), 50.0, "the last key's after it");
        let eased = |ease: &str| {
            let track = track(
                json!({"clock": "c", "item": "i", "property": "x", "keys": [[0, 0], [4, 100]], "ease": ease}),
            );
            value(&track, 1.0)
        };
        assert_eq!(eased("step"), 0.0);
        assert_eq!(eased("linear"), 25.0);
        assert!((eased("in") - 1.5625).abs() < 1e-9, "{}", eased("in"));
        assert!((eased("out") - 57.8125).abs() < 1e-9, "{}", eased("out"));
        assert!((eased("in_out") - 6.25).abs() < 1e-9, "{}", eased("in_out"));
        let words = track(
            json!({"clock": "c", "item": "i", "property": "text", "keys": [[0, "a"], [1, "b"]]}),
        );
        assert_eq!(
            words.sample(0.99),
            Some(Sample::At(&KeyValue::Text("a".to_owned()))),
            "a string steps"
        );
        assert_eq!(
            words.sample(1.0),
            Some(Sample::At(&KeyValue::Text("b".to_owned())))
        );
        let flags = track(
            json!({"clock": "c", "item": "i", "property": "shown", "keys": [[0, true], [1, false]]}),
        );
        assert_eq!(
            flags.sample(0.5),
            Some(Sample::At(&KeyValue::Bool(true))),
            "true or false steps"
        );
        let colours = track(
            json!({"clock": "c", "item": "i", "shape": "s", "property": "fill", "keys": [[0, "red"], [2, "blue"]]}),
        );
        assert!(
            matches!(colours.sample(1.0), Some(Sample::Between(_, _, t)) if t == 0.5),
            "a colour goes along"
        );
        assert_eq!(Ease::InOut.apply(0.5), 0.5);
        assert_eq!(Ease::Step.apply(1.0), 1.0);
        assert_eq!(Ease::Linear.apply(f64::NAN), 0.0);
    }

    #[test]
    fn a_track_moves_an_items_clip_edge_as_a_number_from_0_to_1_eased_from_key_to_key() {
        for edge in Live::CLIP_EDGES {
            for kind in ["image", "button", "scene", "draw"] {
                assert_eq!(
                    Takes::of(On::Item(kind), edge),
                    Some(Takes::Number(0.0, 1.0)),
                    "{edge} of a {kind}"
                );
            }
            assert_eq!(Takes::of(On::Node { pages: false }, edge), None);
        }
        let board = Board::new();
        let one = |wire: serde_json::Value| board.problems(&[track(wire)], &[]);
        let wipe = json!({"clock": "song", "item": "go", "property": "clip_left", "keys": [[0, 1], [4, 0]], "ease": "in_out"});
        assert_eq!(one(wipe.clone()), [], "a wipe from the right");
        let wipe = track(wipe);
        assert_eq!(
            wipe.sample(2.0),
            Some(Sample::Between(
                &KeyValue::Number(1.0),
                &KeyValue::Number(0.0),
                0.5
            ))
        );
        assert!(
            matches!(wipe.sample(1.0), Some(Sample::Between(_, _, t)) if (t - 0.0625).abs() < 1e-9),
            "eased in and out, not stepped"
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "property": "clip_bottom", "keys": [[0, 1.5]]})
            ),
            [at("tracks[0].keys[0]", Code::BadDocument)],
            "past 1"
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "property": "clip_top", "keys": [[0, true]]})
            ),
            [at("tracks[0].keys[0]", Code::BadDocument)],
            "no number"
        );
    }

    #[test]
    fn each_check_is_refused_at_its_place() {
        let board = Board::new();
        let one = |wire: serde_json::Value| board.problems(&[track(wire)], &[]);
        let fine = json!({"clock": "song", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]], [16, [640, 0]]]});
        assert_eq!(one(fine.clone()), []);
        assert_eq!(
            one(
                json!({"clock": "beat", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]]]})
            ),
            [at("tracks[0].clock", Code::NoSuchClock)]
        );
        assert_eq!(
            one(json!({"clock": "song", "item": "gone", "property": "shown", "keys": [[0, true]]})),
            [at("tracks[0].item", Code::NoSuchItem)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "shape": "dot", "property": "shown", "keys": [[0, true]]})
            ),
            [at("tracks[0].shape", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"clock": "song", "node": "lost", "property": "shown", "keys": [[0, true]]})),
            [at("tracks[0].node", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"clock": "song", "property": "shown", "keys": [[0, true]]})),
            [at("tracks[0]", Code::BadDocument)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "node": "deck", "property": "shown", "keys": [[0, true]]})
            ),
            [at("tracks[0]", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"clock": "song", "item": "broken", "property": "nothing", "keys": []})),
            [],
            "an item with a problem of its own says enough"
        );
        // A property its target lacks.
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "shape": "bar", "property": "move", "keys": [[0, [0, 0]]]})
            ),
            [at("tracks[0].property", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"clock": "song", "item": "go", "property": "text", "keys": [[0, "x"]]})),
            [at("tracks[0].property", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"clock": "song", "node": "plain", "property": "page", "keys": [[0, 1]]})),
            [at("tracks[0].property", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"clock": "song", "item": "bars", "property": "colour", "keys": [[0, 1]]})),
            [at("tracks[0].property", Code::BadContent)]
        );
        // Beside a live expression.
        assert_eq!(
            one(json!({"clock": "song", "item": "words", "property": "title", "keys": [[0, "x"]]})),
            [at("tracks[0].property", Code::BadDocument)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "node": "tools", "property": "shown", "keys": [[0, true]]})
            ),
            [at("tracks[0].property", Code::BadDocument)]
        );
        // Keys.
        assert_eq!(
            one(json!({"clock": "song", "item": "go", "property": "shown", "keys": []})),
            [at("tracks[0].keys", Code::BadDocument)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [2, 1], [1, 2]]})
            ),
            [at("tracks[0].keys[2]", Code::BadDocument)],
            "keys out of order"
        );
        assert_eq!(
            one(
                json!({"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [2, "one"]]})
            ),
            [at("tracks[0].keys[1]", Code::BadDocument)],
            "a key of another type"
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "shape": "bar", "property": "opacity", "keys": [[0, 1.5]]})
            ),
            [at("tracks[0].keys[0]", Code::BadDocument)],
            "a number out of range"
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "bars", "shape": "bar", "property": "fill", "keys": [[0, "mauve-ish"]]})
            ),
            [at("tracks[0].keys[0]", Code::BadDocument)],
            "no colour"
        );
        assert_eq!(
            one(json!({"clock": "song", "item": "go", "property": "shown", "keys": [[2e6, true]]})),
            [at("tracks[0].keys[0]", Code::BadDocument)],
            "a beat out of range"
        );
        let long = "x".repeat(MAX_LABEL_BYTES + 1);
        assert_eq!(
            one(json!({"clock": "song", "item": "go", "property": "label", "keys": [[0, long]]})),
            [at("tracks[0].keys[0]", Code::TooLarge)]
        );
        let many: Vec<serde_json::Value> = (0..=MAX_TRACK_KEYS).map(|n| json!([n, true])).collect();
        assert_eq!(
            one(json!({"clock": "song", "item": "go", "property": "shown", "keys": many})),
            [at("tracks[0].keys", Code::TooLarge)],
            "a track's 1,001st key"
        );
        // Eases.
        assert_eq!(
            one(
                json!({"clock": "song", "item": "go", "property": "shown", "keys": [[0, true]], "ease": "linear"})
            ),
            [at("tracks[0].ease", Code::BadDocument)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "notes", "property": "markdown", "keys": [[0, "x"]], "ease": "in"})
            ),
            [at("tracks[0].ease", Code::BadDocument)]
        );
        assert_eq!(
            one(
                json!({"clock": "song", "item": "go", "property": "shown", "keys": [[0, true]], "ease": "step"})
            ),
            []
        );
        // Two tracks on one property.
        assert_eq!(
            board.problems(&[track(fine.clone()), track(fine)], &[]),
            [at("tracks[1]", Code::BadDocument)]
        );
    }

    #[test]
    fn a_track_moves_a_scenes_nodes_and_its_camera_each_as_its_kind_takes_and_never_a_field_that_names_a_value()
     {
        let board = Board::new();
        let one = |wire: serde_json::Value| board.problems(&[track(wire)], &[]);
        let fine = json!([
            {"clock": "song", "item": "view", "shape": "crate", "property": "move", "keys": [[0, [0, 0, 0]], [4, [1, 0, 2]]]},
            {"clock": "song", "item": "view", "shape": "crate", "property": "turn", "keys": [[0, 0], [4, [0, 90, 45]]]},
            {"clock": "song", "item": "view", "shape": "crate", "property": "scale", "keys": [[0, 1], [4, [1, 2, 1]]]},
            {"clock": "song", "item": "view", "shape": "ball", "property": "move", "keys": [[0, [0, 1, 0]]]},
            {"clock": "song", "item": "view", "shape": "rig", "property": "turn", "keys": [[0, 0], [8, 360]]},
            {"clock": "song", "item": "view", "shape": "sun", "property": "strength", "keys": [[0, 0], [2, 3]]},
            {"clock": "song", "item": "view", "shape": "sun", "property": "color", "keys": [[0, "red"], [2, "#ffffff"]]},
            {"clock": "song", "item": "view", "shape": "spot", "property": "turn", "keys": [[0, [90, 0, 0]]]},
            {"clock": "song", "item": "view", "property": "pitch", "keys": [[0, -30], [4, 60]]},
            {"clock": "song", "item": "view", "property": "distance", "keys": [[0, 2], [4, 8]]},
            {"clock": "song", "item": "view", "property": "shown", "keys": [[0, true]]}
        ]);
        let fine: Vec<Track> = serde_json::from_value(fine).unwrap();
        assert_eq!(board.problems(&fine, &[]), []);
        // A three numbers' key reads back as it was written, and eases component by component.
        assert_eq!(
            serde_json::to_value(&fine[0]).unwrap()["keys"][1],
            json!([4, [1, 0, 2]])
        );
        match fine[0].sample(2.0).unwrap() {
            Sample::Between(from, to, t) => {
                assert_eq!(
                    (from.triple(), to.triple(), t),
                    (Some([0.0; 3]), Some([1.0, 0.0, 2.0]), 0.5)
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(
            serde_json::from_value::<Track>(
                json!({"clock": "song", "item": "view", "shape": "crate", "property": "move", "keys": [[0, [1, 2, 3, 4]]]})
            )
            .is_err(),
            "four numbers"
        );
        // A node the scene lacks, as a shape a drawing lacks.
        assert_eq!(
            one(
                json!({"clock": "song", "item": "view", "shape": "chair", "property": "move", "keys": [[0, [0, 0, 0]]]})
            ),
            [at("tracks[0].shape", Code::BadDocument)]
        );
        // A property the node's kind does not take: a solid's strength, an aiming sun's turn, a point light's turn,
        // the camera's fov.
        for (shape, property, key) in [
            (Some("crate"), "strength", json!(1)),
            (Some("crate"), "color", json!("red")),
            (Some("sun"), "turn", json!(90)),
            (Some("lamp"), "turn", json!(90)),
            (Some("crate"), "opacity", json!(1)),
            (None, "fov", json!(40)),
        ] {
            let mut wire =
                json!({"clock": "song", "item": "view", "property": property, "keys": [[0, key]]});
            if let Some(shape) = shape {
                wire["shape"] = json!(shape);
            }
            assert_eq!(
                one(wire),
                [at("tracks[0].property", Code::BadContent)],
                "{shape:?} {property}"
            );
        }
        // A key of the wrong shape or out of range.
        for (shape, property, key) in [
            (Some("crate"), "move", json!([1, 2])),
            (Some("crate"), "move", json!(1)),
            (Some("crate"), "move", json!([0, 2e6, 0])),
            (Some("crate"), "scale", json!([1, 0, 1])),
            (Some("sun"), "strength", json!(-1)),
            (Some("sun"), "color", json!("mauve-ish")),
            (None, "pitch", json!(95)),
            (None, "distance", json!(0)),
        ] {
            let mut wire = json!({"clock": "song", "item": "view", "property": property, "keys": [[0, key.clone()]]});
            if let Some(shape) = shape {
                wire["shape"] = json!(shape);
            }
            assert_eq!(
                one(wire),
                [at("tracks[0].keys[0]", Code::BadDocument)],
                "{property} {key}"
            );
        }
        // A field that names a value of the board's state is moved by no track: the rig's move, the lamp's
        // strength, the camera's yaw and target.
        for (shape, property, key) in [
            (Some("rig"), "move", json!([0, 0, 0])),
            (Some("lamp"), "strength", json!(1)),
            (None, "yaw", json!(10)),
            (None, "target", json!([0, 0, 0])),
        ] {
            let mut wire =
                json!({"clock": "song", "item": "view", "property": property, "keys": [[0, key]]});
            if let Some(shape) = shape {
                wire["shape"] = json!(shape);
            }
            assert_eq!(
                one(wire),
                [at("tracks[0].property", Code::BadDocument)],
                "{shape:?} {property}"
            );
        }
        // A scene's node takes no transition: `shape` is no field a transition takes.
        let transition: Transition = serde_json::from_value(
            json!({"item": "view", "shape": "crate", "property": "shown", "secs": 1}),
        )
        .unwrap();
        assert!(!board.problems(&[], &[transition]).is_empty());
    }

    #[test]
    fn the_caps_of_tracks_and_keys_and_transitions_are_refused_at_their_places() {
        let board = Board::new();
        let flag = |n: usize| json!({"clock": "song", "item": "go", "property": "shown", "keys": (0..n).map(|k| json!([k, true])).collect::<Vec<_>>()});
        let past: Vec<Track> = (0..=MAX_TRACKS).map(|_| track(flag(1))).collect();
        assert_eq!(
            board.problems(&past, &[]),
            [at("tracks", Code::TooLarge)],
            "the 257th track"
        );
        // Ten tracks of 1,000 keys each on ten properties fill the board; the eleventh's first key passes it.
        let properties = [
            ("go", None, "shown"),
            ("go", None, "enabled"),
            ("go", None, "mark"),
            ("bars", None, "shown"),
            ("bars", None, "mark"),
            ("words", None, "shown"),
            ("words", None, "mark"),
            ("notes", None, "shown"),
            ("notes", None, "mark"),
            ("bars", Some("bar"), "shown"),
            ("bars", Some("playhead"), "shown"),
        ];
        let full: Vec<Track> = properties
            .iter()
            .enumerate()
            .map(|(index, (item, shape, property))| {
                let count = if index < 10 { MAX_TRACK_KEYS } else { 1 };
                let mut wire = flag(count);
                wire["item"] = json!(item);
                wire["property"] = json!(property);
                if let Some(shape) = shape {
                    wire["shape"] = json!(shape);
                }
                track(wire)
            })
            .collect();
        assert_eq!(
            board.problems(&full, &[]),
            [at("tracks[10].keys", Code::TooLarge)],
            "the board's 10,001st key"
        );
        let fade = |n: usize| -> Transition {
            serde_json::from_value(
                json!({"item": "go", "property": "shown", "secs": 0.1 * (n % 10 + 1) as f64}),
            )
            .unwrap()
        };
        let many: Vec<Transition> = (0..=MAX_TRANSITIONS).map(fade).collect();
        assert_eq!(
            board.problems(&[], &many),
            [at("transitions", Code::TooLarge)],
            "the 257th transition"
        );
    }

    #[test]
    fn a_transition_eases_a_pages_page_or_a_shown_over_its_secs_and_never_steps() {
        let board = Board::new();
        let one = |wire: serde_json::Value| -> Vec<(String, Code)> {
            board.problems(&[], &[serde_json::from_value(wire).unwrap()])
        };
        assert_eq!(
            one(json!({"node": "deck", "property": "page", "secs": 0.4})),
            []
        );
        assert_eq!(
            one(json!({"item": "go", "property": "shown", "secs": 10})),
            []
        );
        assert_eq!(
            one(json!({"node": "plain", "property": "shown", "secs": 0.2, "ease": "out"})),
            []
        );
        assert_eq!(
            one(json!({"node": "deck", "property": "page", "secs": 0})),
            [at("transitions[0].secs", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"node": "deck", "property": "page", "secs": 10.5})),
            [at("transitions[0].secs", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"node": "deck", "property": "page", "secs": 1, "ease": "step"})),
            [at("transitions[0].ease", Code::BadDocument)]
        );
        assert_eq!(
            one(json!({"node": "plain", "property": "page", "secs": 1})),
            [at("transitions[0].property", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"item": "go", "property": "label", "secs": 1})),
            [at("transitions[0].property", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"item": "bars", "shape": "bar", "property": "shown", "secs": 1})),
            [at("transitions[0].shape", Code::BadContent)]
        );
        assert_eq!(
            one(json!({"item": "gone", "property": "shown", "secs": 1})),
            [at("transitions[0].item", Code::NoSuchItem)]
        );
        assert_eq!(
            one(json!({"node": "lost", "property": "shown", "secs": 1})),
            [at("transitions[0].node", Code::BadDocument)]
        );
        let twice: Vec<Transition> = serde_json::from_value(json!([
            {"node": "deck", "property": "page", "secs": 1}, {"node": "deck", "property": "page", "secs": 2}
        ]))
        .unwrap();
        assert_eq!(
            board.problems(&[], &twice),
            [at("transitions[1]", Code::BadDocument)]
        );
    }
}
