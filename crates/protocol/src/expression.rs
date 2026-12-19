//! Expressions and live properties (canvas #42): a property of an item, or whether a layout's node shows, that follows
//! the board's state, and a `set` that computes the value it sets. Content is never executed: an expression is a JSON
//! tree of a fixed list of operators over the board's values, with no loop and nothing a board defines, and at most
//! [`MAX_EXPRESSION_NODES`] nodes and [`MAX_EXPRESSION_DEPTH`] deep ([`Expression`]); a board's expressions hold at
//! most [`MAX_BOARD_EXPRESSION_NODES`] nodes together ([`board_expression_problem`]).
//!
//! ```json
//! {"choose": [{"value": "on"}, "Stop", "Start"]}
//! {"format": ["{} of {}", {"add": [{"value": "slide"}, 1]}, 3]}
//! {"and": [{"ne": [{"value": "question"}, ""]}, {"not": {"value": "busy"}}]}
//! ```
//!
//! An item's `live` gives some of its properties as expressions ([`Live`]): `shown`, `title`, `caption` and `mark` on
//! any item, `enabled` and `label` on a control, `text` on a text and `markdown` on a Markdown, and the four edges it is
//! drawn within on any item, `clip_left`, `clip_top`, `clip_right` and `clip_bottom` (canvas #24). A layout's node
//! gives `shown` alone. An expression is checked where the document or the patch is: its own rules first, whatever the board
//! declares ([`Expression::check`], [`Live::check`]), then the values it names, which the board's state must declare,
//! of the types its operators take, and the type it gives, which must be its property's or its name's
//! ([`Expression::type_in`], [`live_problems`]). It is evaluated with the board's values as the board is drawn, and
//! with each action as it runs ([`Expression::eval`]), copying none of the values it reads
//! ([`Expression::evaluate`]).

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Serialize, Serializer};

use crate::clock::{Clock, ClockNow, Clocks};
use crate::control::shown;
use crate::{
    Action, Code, Failure, Id, Keys, Lists, MAX_ACTIONS, MAX_BOARD_EXPRESSION_NODES, MAX_CLOCKS,
    MAX_CUES, MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_NODES, MAX_KEYS, MAX_LAYOUT_NODES,
    MAX_STATE_TEXT_BYTES, MAX_WHENS, Node, Problem, StateType, StateValue, When,
};

/// What every expression that does not read is told it is.
const AN_EXPRESSION: &str = "an expression is a number, true or false, a string, or an object of one operator, such \
                             as {\"value\": \"<name>\"} or {\"add\": [...]}";

/// What a failure of an expression's types or names hints at.
const TYPES_HINT: &str = "docs/protocol.md, \"Live properties\", lists each operator with the types it takes and \
                          gives; `canvas kinds operators` lists them";

/// An operator of two or more expressions: a comparison, `and` and `or`, or arithmetic. `not`, `choose` and `format`
/// have shapes of their own ([`Expression`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    /// Whether two values of one type are equal: true or false.
    Eq,
    /// Whether two values of one type differ: true or false.
    Ne,
    /// Whether the first number is below the second.
    Lt,
    /// Whether the first number is at most the second.
    Le,
    /// Whether the first number is above the second.
    Gt,
    /// Whether the first number is at least the second.
    Ge,
    /// Whether every one of two or more true or false values is true.
    And,
    /// Whether one of two or more true or false values is true.
    Or,
    /// The sum of two or more numbers, added in their order: a sum past the largest number a number holds is that
    /// number, of its sign.
    Add,
    /// The product of two or more numbers, multiplied in their order: a product past the largest number a number
    /// holds is that number, of its sign.
    Mul,
    /// The first number less the second: past the largest number a number holds, that number, of its sign.
    Sub,
    /// The first number divided by the second; 0 for a division by 0; past the largest number a number holds, that
    /// number, of its sign.
    Div,
    /// The remainder of the first number divided by the second, from 0 up to the second's size; 0 for a division by 0.
    Mod,
    /// Since 0.1.0 (canvas #85): the least of two or more numbers.
    Min,
    /// Since 0.1.0 (canvas #85): the greatest of two or more numbers.
    Max,
    /// Since 0.1.0 (canvas #85): the angle of the point `[y, x]`, y first, in degrees from -180 to 180, counted from
    /// the x axis toward the y axis; 0 for the point `[0, 0]`.
    Atan2,
    /// Since 0.1.0 (canvas #85): the first of three numbers held from the second up to the third; the third where the
    /// second is above it.
    Clamp,
}

/// How many expressions an operator's list holds ([`Operator::count`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// Exactly two.
    Two,
    /// Exactly three.
    Three,
    /// Two or more.
    TwoOrMore,
    /// One or more.
    OneOrMore,
}

impl Count {
    /// As a message says it: "two", "three", "two or more", "one or more".
    pub fn said(self) -> &'static str {
        match self {
            Self::Two => "two",
            Self::Three => "three",
            Self::TwoOrMore => "two or more",
            Self::OneOrMore => "one or more",
        }
    }

    /// Whether a list of `len` expressions is one of this many.
    pub fn fits(self, len: usize) -> bool {
        match self {
            Self::Two => len == 2,
            Self::Three => len == 3,
            Self::TwoOrMore => len >= 2,
            Self::OneOrMore => len >= 1,
        }
    }
}

impl Operator {
    /// Every operator, in the order the protocol page lists them.
    pub const ALL: [Self; 17] = [
        Self::Eq,
        Self::Ne,
        Self::Lt,
        Self::Le,
        Self::Gt,
        Self::Ge,
        Self::And,
        Self::Or,
        Self::Add,
        Self::Sub,
        Self::Mul,
        Self::Div,
        Self::Mod,
        Self::Min,
        Self::Max,
        Self::Atan2,
        Self::Clamp,
    ];

    /// Its key on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
            Self::And => "and",
            Self::Or => "or",
            Self::Add => "add",
            Self::Mul => "mul",
            Self::Sub => "sub",
            Self::Div => "div",
            Self::Mod => "mod",
            Self::Min => "min",
            Self::Max => "max",
            Self::Atan2 => "atan2",
            Self::Clamp => "clamp",
        }
    }

    /// The operator whose key is `name`, if there is one.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|operator| operator.name() == name)
    }

    /// Whether it takes exactly two expressions; of the others, `clamp` takes three, and `and`, `or`, `add`, `mul`,
    /// `min` and `max` two or more ([`Operator::count`]).
    pub fn takes_two(self) -> bool {
        self.count() == Count::Two
    }

    /// How many expressions its list holds.
    pub fn count(self) -> Count {
        match self {
            Self::And | Self::Or | Self::Add | Self::Mul | Self::Min | Self::Max => {
                Count::TwoOrMore
            }
            Self::Clamp => Count::Three,
            _ => Count::Two,
        }
    }

    /// The type each of its expressions gives; `None` for `eq` and `ne`, which take two of any one type.
    pub fn takes(self) -> Option<StateType> {
        match self {
            Self::Eq | Self::Ne => None,
            Self::And | Self::Or => Some(StateType::Bool),
            _ => Some(StateType::Number),
        }
    }

    /// The type it gives.
    pub fn gives(self) -> StateType {
        match self {
            Self::Add
            | Self::Mul
            | Self::Sub
            | Self::Div
            | Self::Mod
            | Self::Min
            | Self::Max
            | Self::Atan2
            | Self::Clamp => StateType::Number,
            _ => StateType::Bool,
        }
    }
}

/// A function of one expression, which gives a number (canvas #85): written with its expression as it is, not in a
/// list, as `not` is, such as `{"sin": {"value": "yaw"}}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    /// A number without its sign.
    Abs,
    /// The whole number at or below a number.
    Floor,
    /// The whole number nearest a number, a half going away from 0.
    Round,
    /// The square root of a number; 0 for a number below 0.
    Sqrt,
    /// The sine of an angle in degrees, as every angle of the canvas is in degrees: exactly 0, 1 or -1 at a multiple of
    /// 90.
    Sin,
    /// The cosine of an angle in degrees: exactly 0, 1 or -1 at a multiple of 90.
    Cos,
    /// How many characters a text holds.
    Len,
}

impl Function {
    /// Every function, in the order the protocol page lists them.
    pub const ALL: [Self; 7] = [
        Self::Abs,
        Self::Floor,
        Self::Round,
        Self::Sqrt,
        Self::Sin,
        Self::Cos,
        Self::Len,
    ];

    /// Its key on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Abs => "abs",
            Self::Floor => "floor",
            Self::Round => "round",
            Self::Sqrt => "sqrt",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Len => "len",
        }
    }

    /// The function whose key is `name`, if there is one.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|function| function.name() == name)
    }

    /// The type its expression gives: text for `len`, a number for the others.
    pub fn takes(self) -> StateType {
        match self {
            Self::Len => StateType::Text,
            _ => StateType::Number,
        }
    }

    /// What it gives of `number`; `len` takes no number, and gives it back.
    fn of(self, number: f64) -> f64 {
        match self {
            Self::Abs => number.abs(),
            Self::Floor => number.floor(),
            Self::Round => number.round(),
            Self::Sqrt => number.max(0.0).sqrt(),
            Self::Sin => sine(number),
            Self::Cos => sine(number + 90.0),
            Self::Len => number,
        }
    }
}

/// The sine of `degrees`: exactly 0, 1 or -1 at a multiple of 90, where the sine of the angle in radians, which holds
/// no multiple of a quarter turn exactly, would be a little off, so that a quarter turn moves something along one axis
/// alone, and what an expression compares or shows is what the person expects.
fn sine(degrees: f64) -> f64 {
    let turned = degrees.rem_euclid(360.0);
    if turned == 0.0 || turned == 180.0 {
        0.0
    } else if turned == 90.0 {
        1.0
    } else if turned == 270.0 {
        -1.0
    } else {
        turned.to_radians().sin()
    }
}

/// A number from 0 up to 1 that follows from `numbers` alone, in their order (canvas #85): the same numbers give the
/// same number, on every machine and in every build, and numbers that differ give numbers that look unrelated, spread
/// evenly. Each number's 64 bits are mixed in with the finalizer of SplitMix64, 0 and -0 alike, as they compare.
fn scattered(numbers: impl IntoIterator<Item = f64>) -> f64 {
    fn mixed(bits: u64) -> u64 {
        let bits = (bits ^ (bits >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let bits = (bits ^ (bits >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        bits ^ (bits >> 31)
    }
    const STEP: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut state = STEP;
    for number in numbers {
        let bits = if number == 0.0 { 0 } else { number.to_bits() };
        state = mixed(state ^ bits).wrapping_add(STEP);
    }
    // The top 53 bits, which a 64-bit float holds exactly: from 0 up to 1, never 1.
    (mixed(state) >> 11) as f64 / (1u64 << 53) as f64
}

/// An expression, which computes a value from the board's values: a literal, a value of the board's state, or an
/// operator over expressions. On the wire a literal is written as it is, and anything else as an object of one key,
/// the operator's:
///
/// - a number, `true` or `false`, or a string;
/// - `{"value": "<name>"}`: a value of the board's state;
/// - `{"eq": [a, b]}` and `{"ne": [a, b]}`, two of one type; `{"lt": [a, b]}`, `le`, `gt` and `ge`, two numbers: true
///   or false;
/// - `{"and": [...]}` and `{"or": [...]}`, two or more true or false; `{"not": x}`: true or false;
/// - `{"add": [...]}` and `{"mul": [...]}`, two or more numbers; `{"sub": [a, b]}`, `{"div": [a, b]}` and
///   `{"mod": [a, b]}`: a number. A division or a remainder by 0 gives 0, and a remainder is from 0 up to the
///   divisor's size, as for turning pages round; a result past the largest number a number holds is that number, of
///   its sign;
/// - `{"choose": [condition, then, else]}`: `then` while the condition is true, `else` while it is false, of one type;
/// - `{"format": ["<template>", x, ...]}`: text, each `{}` of the template taking the next value as text, a whole
///   number with no decimal point, `true` or `false`, or a string as it is; `{{` and `}}` write a brace.
/// - since 0.1.0 (canvas #85), `{"abs": x}`, `{"floor": x}`, `{"round": x}`, `{"sqrt": x}`, `{"sin": x}` and
///   `{"cos": x}`, of one number, not in a list, an angle in degrees; `{"len": x}`, the characters of a text;
///   `{"min": [...]}` and `{"max": [...]}`, of two or more numbers; `{"atan2": [y, x]}`, an angle in degrees;
///   `{"clamp": [x, from, to]}`; `{"lookup": [index, a, b, ...]}`, the one of those after the index at it, counted
///   from 0; and `{"random": [seed, ...]}`, a number from 0 up to 1 that follows from its numbers alone.
/// - since 0.1.0 (canvas #97), `{"held": "<key>"}`: true while the person holds the key down.
///
/// What does not keep that shape does not read. What reads keeps its own rules ([`Expression::check`]), and the types
/// its operators take ([`Expression::type_in`]), where its document or patch is checked.
#[derive(Debug, Clone, PartialEq)]
pub enum Expression {
    /// A number, true or false, or a string, as written.
    Literal(StateValue),
    /// The value of the board's state of this name.
    Value(Id),
    /// An operator over its expressions, two or more.
    Apply(Operator, Vec<Expression>),
    /// The other of true and false.
    Not(Box<Expression>),
    /// `then` while the condition is true, `else` while it is false: `[condition, then, else]`.
    Choose(Box<[Expression; 3]>),
    /// The template, and the values each of its `{}` takes, in their order.
    Format(Template, Vec<Expression>),
    /// Since 0.1.0 (canvas #49): the position of the board's clock of this name, in beats, as it stands as the
    /// expression is worked out ([`crate::clock`]).
    Clock(Id),
    /// Since 0.1.0 (canvas #49): whether the board's clock of this name runs: true while it plays, false while it
    /// stands.
    Playing(Id),
    /// Since 0.1.0 (canvas #30): whether the board's sound item of this id plays: true from the frame it starts to
    /// the frame it ends or is stopped ([`crate::sound`]).
    Sounding(Id),
    /// Since 0.1.0 (canvas #85): a function of one expression, which gives a number.
    Of(Function, Box<Expression>),
    /// Since 0.1.0 (canvas #85): `[index, a, b, ...]`, the one of the expressions after the index that stands at it,
    /// counted from 0: the index's whole part, held to the first and the last. They are of one type, which it gives,
    /// and only the one it gives is worked out.
    Lookup(Vec<Expression>),
    /// Since 0.1.0 (canvas #85): a number from 0 up to 1 that follows from its numbers alone, one or more: the same
    /// numbers give the same number, and others one that looks unrelated. So a board draws a number at random from a
    /// number that changes, a count it steps or a clock's position, and stays a function of its values.
    Random(Vec<Expression>),
    /// Since 0.1.0 (canvas #97): whether the person holds this key down, as a document's `keys` names a key, without
    /// `Ctrl+` or `Shift+` ([`crate::action::read_held_key`]): true while it is down, its board is in front and no
    /// widget has the keyboard, and false everywhere else, in a picture as well.
    Held(String),
}

/// A format's template ([`Expression::Format`]): as it was written, which it writes back, and read into its parts once,
/// as it is read, so that evaluating the format reads it no more.
#[derive(Debug, Clone)]
pub struct Template {
    written: String,
    /// Its words and its `{}`, in their order; or why it does not read, a brace alone, which its check tells
    /// ([`Expression::check`]).
    pieces: Result<Vec<Piece>, String>,
}

/// A part of a format's template ([`Template`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    /// Words: the template's text in this range of its bytes. A brace written twice is one brace of words, the
    /// range that ends with the first of the two.
    Words(Range<usize>),
    /// A `{}`, where the next value goes.
    Value,
}

impl Template {
    /// The template `written`, read into its parts.
    pub fn new(written: String) -> Self {
        let pieces = template_pieces(&written);
        Self { written, pieces }
    }

    /// The template as it was written.
    pub fn as_str(&self) -> &str {
        &self.written
    }
}

/// Two templates are equal as they are written, which their parts follow from.
impl PartialEq for Template {
    fn eq(&self, other: &Self) -> bool {
        self.written == other.written
    }
}

impl Expression {
    /// Every operator's key, as the protocol page lists them: `value`, the comparisons, `and`, `or`, `not`, the
    /// arithmetic, `choose` and `format`, what reads a clock or a sound, the functions of canvas #85, and `held`.
    pub const OPERATORS: [&'static str; 34] = [
        "value", "eq", "ne", "lt", "le", "gt", "ge", "and", "or", "not", "add", "sub", "mul",
        "div", "mod", "choose", "format", "clock", "playing", "sounding", "abs", "floor", "round",
        "sqrt", "sin", "cos", "atan2", "min", "max", "clamp", "lookup", "len", "random", "held",
    ];

    /// The expressions in it, in their order: an operator's, `not`'s one, `choose`'s three and the values of a
    /// `format`; none for a literal or a value.
    pub fn children(&self) -> &[Expression] {
        match self {
            Self::Literal(_)
            | Self::Value(_)
            | Self::Clock(_)
            | Self::Playing(_)
            | Self::Sounding(_)
            | Self::Held(_) => &[],
            Self::Apply(_, children)
            | Self::Format(_, children)
            | Self::Lookup(children)
            | Self::Random(children) => children,
            Self::Not(child) | Self::Of(_, child) => std::slice::from_ref(&**child),
            Self::Choose(three) => &three[..],
        }
    }

    /// Its key on the wire; none for a literal.
    pub fn key(&self) -> Option<&'static str> {
        match self {
            Self::Literal(_) => None,
            Self::Value(_) => Some("value"),
            Self::Apply(operator, _) => Some(operator.name()),
            Self::Not(_) => Some("not"),
            Self::Choose(_) => Some("choose"),
            Self::Format(..) => Some("format"),
            Self::Clock(_) => Some("clock"),
            Self::Playing(_) => Some("playing"),
            Self::Sounding(_) => Some("sounding"),
            Self::Of(function, _) => Some(function.name()),
            Self::Lookup(_) => Some("lookup"),
            Self::Random(_) => Some("random"),
            Self::Held(_) => Some("held"),
        }
    }

    /// Adds the keys of the operators it uses ([`Expression::key`]) to `found`, depth first, each once.
    fn collect_keys(&self, found: &mut Vec<&'static str>) {
        if let Some(key) = self.key()
            && !found.contains(&key)
        {
            found.push(key);
        }
        for child in self.children() {
            child.collect_keys(found);
        }
    }

    /// How many nodes it has: itself and every expression in it, a format's template counted with its format.
    pub fn nodes(&self) -> usize {
        1 + self.children().iter().map(Self::nodes).sum::<usize>()
    }

    /// How deep it goes: its nodes from itself to a literal or a value, both counted, on the longest way down.
    pub fn depth(&self) -> usize {
        1 + self.children().iter().map(Self::depth).max().unwrap_or(0)
    }

    /// The names of the board's state it reads, depth first, a name once for each place that names it.
    pub fn names(&self) -> Vec<&Id> {
        let mut found = Vec::new();
        self.collect_names(&mut found);
        found
    }

    fn collect_names<'a>(&'a self, found: &mut Vec<&'a Id>) {
        if let Self::Value(name) = self {
            found.push(name);
        }
        for child in self.children() {
            child.collect_names(found);
        }
    }

    /// The names of the board's clocks it reads, by `clock` and `playing`, depth first, a name once for each place
    /// that names it. Its board must declare each ([`crate::clock::clock_use_problems`]).
    pub fn clocks(&self) -> Vec<&Id> {
        let mut found = Vec::new();
        self.collect_clocks(&mut found);
        found
    }

    fn collect_clocks<'a>(&'a self, found: &mut Vec<&'a Id>) {
        if let Self::Clock(name) | Self::Playing(name) = self {
            found.push(name);
        }
        for child in self.children() {
            child.collect_clocks(found);
        }
    }

    /// The keys it reads, by `held`, depth first, a key once for each place that names it (canvas #97).
    pub fn held_keys(&self) -> Vec<&str> {
        let mut found = Vec::new();
        self.collect_held(&mut found);
        found
    }

    fn collect_held<'a>(&'a self, found: &mut Vec<&'a str>) {
        if let Self::Held(key) = self {
            found.push(key);
        }
        for child in self.children() {
            child.collect_held(found);
        }
    }

    /// Whether it keeps its own rules, whatever the board declares: at most [`MAX_EXPRESSION_NODES`] nodes and
    /// [`MAX_EXPRESSION_DEPTH`] deep, which are [`Code::TooLarge`]; each string at most [`MAX_STATE_TEXT_BYTES`],
    /// [`Code::TooLarge`] too; each format's template with one `{}` for each value, and no brace alone but in `{}`,
    /// `{{` or `}}`, [`Code::BadDocument`]; and each `held` a key a board may ask about
    /// ([`crate::action::read_held_key`]), [`Code::BadDocument`] too. A failure inside it names where, such as `at
    /// add[1].format`.
    pub fn check(&self) -> Result<(), Failure> {
        let nodes = self.nodes();
        if nodes > MAX_EXPRESSION_NODES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the expression has {nodes} nodes, past the {MAX_EXPRESSION_NODES} one expression has, its \
                     literals and values counted"
                ),
                "compute less in one expression: a `when` can `set` a value from a part of it, which another \
                 expression then names",
            ));
        }
        let depth = self.depth();
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the expression goes {depth} deep, past the {MAX_EXPRESSION_DEPTH} one expression goes, from \
                     its operator down to a literal or a value"
                ),
                "nest fewer operators: `and`, `or`, `add` and `mul` take more than two at once",
            ));
        }
        self.check_at("")
    }

    fn check_at(&self, at: &str) -> Result<(), Failure> {
        match self {
            Self::Literal(StateValue::Text(text)) if text.len() > MAX_STATE_TEXT_BYTES => {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "the expression's string{} holds {} bytes, past the cap of {MAX_STATE_TEXT_BYTES}",
                        place(at),
                        text.len()
                    ),
                    "keep the strings of an expression short, as a value of a board's state is: a long text is an \
                     item's content",
                ));
            }
            Self::Format(template, values) => {
                if template.written.len() > MAX_STATE_TEXT_BYTES {
                    return Err(Failure::new(
                        Code::TooLarge,
                        format!(
                            "the template of the format{} holds {} bytes, past the cap of {MAX_STATE_TEXT_BYTES}",
                            place(at),
                            template.written.len()
                        ),
                        "keep a template short, as a value of a board's state is",
                    ));
                }
                let holes = template
                    .pieces
                    .as_ref()
                    .map_err(|why| {
                        Failure::new(
                            Code::BadDocument,
                            format!("the template of the format{} {why}", place(at)),
                            "write `{}` where a value goes, and `{{` and `}}` for a brace",
                        )
                    })?
                    .iter()
                    .filter(|piece| **piece == Piece::Value)
                    .count();
                if holes != values.len() {
                    return Err(Failure::new(
                        Code::BadDocument,
                        format!(
                            "the template of the format{} has {holes} `{{}}` and the format {} values after it",
                            place(at),
                            values.len()
                        ),
                        "give the format one value for each `{}` of its template, in their order",
                    ));
                }
            }
            Self::Held(key) => {
                crate::action::read_held_key(key).map_err(|failure| {
                    Failure::new(
                        failure.code,
                        format!("{}{}", failure.message, place(at)),
                        failure.hint,
                    )
                })?;
            }
            _ => {}
        }
        for (index, child) in self.children().iter().enumerate() {
            child.check_at(&self.child_at(at, index))?;
        }
        Ok(())
    }

    /// Where its expression `index` is, when it is at `at`: `add[1]`, `choose[0].not`.
    fn child_at(&self, at: &str, index: usize) -> String {
        let here = match self {
            Self::Not(_) => "not".to_owned(),
            Self::Of(function, _) => function.name().to_owned(),
            // A format's values follow its template, the first of its list.
            Self::Format(..) => format!("format[{}]", index + 1),
            _ => format!("{}[{index}]", self.key().unwrap_or_default()),
        };
        if at.is_empty() {
            here
        } else {
            format!("{at}.{here}")
        }
    }

    /// The type it gives with the board's state as `declared` gives it, or the failure of the first value it names
    /// that the state does not declare ([`Code::NoSuchState`]), or of the first operator given a type it does not take
    /// ([`Code::BadDocument`]). `declared` gives the type of a name's starting value, `None` for a name the state does
    /// not declare, and `Some(None)` for one it declares with a starting value that does not read, a problem of its
    /// own: the type of what names it is not known, `None`, and nothing is told of it.
    pub fn type_in(
        &self,
        declared: &dyn Fn(&Id) -> Option<Option<StateType>>,
    ) -> Result<Option<StateType>, Failure> {
        self.type_at("", declared)
    }

    fn type_at(
        &self,
        at: &str,
        declared: &dyn Fn(&Id) -> Option<Option<StateType>>,
    ) -> Result<Option<StateType>, Failure> {
        let mut types = Vec::with_capacity(self.children().len());
        for (index, child) in self.children().iter().enumerate() {
            let child_at = self.child_at(at, index);
            let gives = child.type_at(&child_at, declared)?;
            types.push((child_at, gives));
        }
        let wrong = |what: String| Failure::new(Code::BadDocument, what, TYPES_HINT);
        match self {
            Self::Literal(value) => Ok(Some(value.type_of())),
            Self::Value(name) => match declared(name) {
                None => Err(Failure::new(
                    Code::NoSuchState,
                    format!(
                        "the expression names `{name}`{}, which the board's state does not declare",
                        place(at)
                    ),
                    format!(
                        "declare `{name}` in the board's `state` with a starting value, or name a value it declares"
                    ),
                )),
                Some(given) => Ok(given),
            },
            Self::Apply(operator, _) => {
                match operator.takes() {
                    Some(takes) => {
                        if let Some((child, Some(gives))) = types
                            .iter()
                            .find(|(_, gives)| gives.is_some_and(|gives| gives != takes))
                        {
                            return Err(wrong(format!(
                                "`{}`{} takes {}, and `{child}` gives {}",
                                operator.name(),
                                place(at),
                                plural(takes),
                                gives.a_value()
                            )));
                        }
                    }
                    None => {
                        if let [(_, Some(one)), (_, Some(other))] = types.as_slice()
                            && one != other
                        {
                            return Err(wrong(format!(
                                "`{}`{} compares two of one type, and this one {} with {}",
                                operator.name(),
                                place(at),
                                one.a_value(),
                                other.a_value()
                            )));
                        }
                    }
                }
                Ok(Some(operator.gives()))
            }
            Self::Not(_) => {
                if let [(child, Some(gives))] = types.as_slice()
                    && *gives != StateType::Bool
                {
                    return Err(wrong(format!(
                        "`not`{} takes true or false, and `{child}` gives {}",
                        place(at),
                        gives.a_value()
                    )));
                }
                Ok(Some(StateType::Bool))
            }
            Self::Choose(_) => {
                let [(condition, given), (_, then), (_, otherwise)] = types.as_slice() else {
                    return Ok(None);
                };
                if let Some(given) = given
                    && *given != StateType::Bool
                {
                    return Err(wrong(format!(
                        "`choose`{} takes true or false first, and `{condition}` gives {}",
                        place(at),
                        given.a_value()
                    )));
                }
                if let (Some(then), Some(otherwise)) = (then, otherwise)
                    && then != otherwise
                {
                    return Err(wrong(format!(
                        "`choose`{} gives what its second and its third give, of one type, and the second gives {} \
                         and the third {}",
                        place(at),
                        then.a_value(),
                        otherwise.a_value()
                    )));
                }
                Ok(then.or(*otherwise))
            }
            Self::Format(..) => Ok(Some(StateType::Text)),
            // The clock it names is checked against the board's clocks on its own ([`crate::clock`]).
            Self::Clock(_) => Ok(Some(StateType::Number)),
            // The sound it names is checked against the board's items on its own ([`crate::sound`]).
            Self::Playing(_) | Self::Sounding(_) | Self::Held(_) => Ok(Some(StateType::Bool)),
            Self::Of(function, _) => {
                let takes = function.takes();
                if let [(child, Some(gives))] = types.as_slice()
                    && *gives != takes
                {
                    return Err(wrong(format!(
                        "`{}`{} takes {}, and `{child}` gives {}",
                        function.name(),
                        place(at),
                        takes.a_value(),
                        gives.a_value()
                    )));
                }
                Ok(Some(StateType::Number))
            }
            Self::Random(_) => {
                if let Some((child, Some(gives))) = types
                    .iter()
                    .find(|(_, gives)| gives.is_some_and(|gives| gives != StateType::Number))
                {
                    return Err(wrong(format!(
                        "`random`{} takes numbers, and `{child}` gives {}",
                        place(at),
                        gives.a_value()
                    )));
                }
                Ok(Some(StateType::Number))
            }
            Self::Lookup(_) => {
                let Some(((index, given), among)) = types.split_first() else {
                    return Ok(None);
                };
                if let Some(given) = given
                    && *given != StateType::Number
                {
                    return Err(wrong(format!(
                        "`lookup`{} takes a number first, the place it looks at, and `{index}` gives {}",
                        place(at),
                        given.a_value()
                    )));
                }
                let mut known = among
                    .iter()
                    .filter_map(|(child, gives)| gives.map(|gives| (child, gives)));
                let first = known.next();
                if let Some((first_at, first)) = first
                    && let Some((other_at, other)) = known.find(|(_, gives)| *gives != first)
                {
                    return Err(wrong(format!(
                        "`lookup`{} looks among expressions of one type, and `{first_at}` gives {} and `{other_at}` {}",
                        place(at),
                        first.a_value(),
                        other.a_value()
                    )));
                }
                Ok(first.map(|(_, gives)| gives))
            }
        }
    }

    /// Its value with the board's values as `value` gives them, by name; none when it has none: a name with no value
    /// or an operator given a type it does not take, which the checks keep a board from, a text past
    /// [`MAX_STATE_TEXT_BYTES`], or one deeper than [`MAX_EXPRESSION_DEPTH`]. A number past what a 64-bit float
    /// holds is the largest one, of its sign, at each step of the arithmetic. What has none falls back on what its
    /// property is without it, a `shown` or an `enabled` counts it as false, and a `set` of it sets nothing.
    pub fn eval<'v>(&self, value: &dyn Fn(&Id) -> Option<&'v StateValue>) -> Option<StateValue> {
        self.evaluate(value).map(Cow::into_owned)
    }

    /// Its value as [`Expression::eval`] gives it, with the board's clocks as `clock` gives them, by name: a clock's
    /// position in beats and whether it runs, as they stand as it is worked out; none for a clock the board does not
    /// have, which the checks keep a board from. Whether a sound item plays `sounding` gives, by its id; none for an
    /// item that is no sound of the board's, which a `sounding` then has as false. Whether the person holds a key
    /// down `held` gives, by the key's name (canvas #97).
    pub fn eval_with<'v>(
        &self,
        value: &dyn Fn(&Id) -> Option<&'v StateValue>,
        clock: &dyn Fn(&Id) -> Option<ClockNow>,
        sounding: &dyn Fn(&Id) -> Option<bool>,
        held: &dyn Fn(&str) -> bool,
    ) -> Option<StateValue> {
        self.evaluate_with(value, clock, sounding, held)
            .map(Cow::into_owned)
    }

    /// Its value as [`Expression::eval`] gives it, borrowed where it can be: a literal, a value of the board's and
    /// what a `choose` or a `lookup` gives are not copied, so only a `format` makes a new text, and evaluating it as a
    /// board is drawn copies none of the values it reads. No key is held.
    pub fn evaluate<'a, 'v: 'a>(
        &'a self,
        value: &dyn Fn(&Id) -> Option<&'v StateValue>,
    ) -> Option<Cow<'a, StateValue>> {
        self.eval_within(
            value,
            &|_| None,
            &|_| None,
            &|_| false,
            MAX_EXPRESSION_DEPTH,
        )
    }

    /// Its value as [`Expression::evaluate`] gives it, with the board's clocks as `clock` gives them, its sounds as
    /// `sounding` gives them and the keys the person holds as `held` gives them ([`Expression::eval_with`]).
    pub fn evaluate_with<'a, 'v: 'a>(
        &'a self,
        value: &dyn Fn(&Id) -> Option<&'v StateValue>,
        clock: &dyn Fn(&Id) -> Option<ClockNow>,
        sounding: &dyn Fn(&Id) -> Option<bool>,
        held: &dyn Fn(&str) -> bool,
    ) -> Option<Cow<'a, StateValue>> {
        self.eval_within(value, clock, sounding, held, MAX_EXPRESSION_DEPTH)
    }

    fn eval_within<'a, 'v: 'a>(
        &'a self,
        value: &dyn Fn(&Id) -> Option<&'v StateValue>,
        clock: &dyn Fn(&Id) -> Option<ClockNow>,
        sounding: &dyn Fn(&Id) -> Option<bool>,
        held: &dyn Fn(&str) -> bool,
        depth: usize,
    ) -> Option<Cow<'a, StateValue>> {
        let depth = depth.checked_sub(1)?;
        let of = |child: &'a Expression| child.eval_within(value, clock, sounding, held, depth);
        let number = |child: &'a Expression| match *of(child)? {
            StateValue::Number(number) => Some(number),
            _ => None,
        };
        let truth = |child: &'a Expression| match *of(child)? {
            StateValue::Bool(truth) => Some(truth),
            _ => None,
        };
        let made = |value: StateValue| Some(Cow::Owned(value));
        match self {
            Self::Literal(literal) => Some(Cow::Borrowed(literal)),
            Self::Value(name) => value(name).map(Cow::Borrowed),
            Self::Clock(name) => made(StateValue::Number(clock(name)?.position)),
            Self::Playing(name) => made(StateValue::Bool(clock(name)?.playing)),
            Self::Sounding(item) => made(StateValue::Bool(sounding(item).unwrap_or(false))),
            Self::Held(key) => made(StateValue::Bool(held(key))),
            Self::Not(child) => made(StateValue::Bool(!truth(child)?)),
            Self::Of(Function::Len, child) => match &*of(child)? {
                StateValue::Text(text) => made(StateValue::Number(text.chars().count() as f64)),
                _ => None,
            },
            Self::Of(function, child) => {
                made(StateValue::Number(saturated(function.of(number(child)?))?))
            }
            Self::Random(seeds) => {
                let mut numbers = Vec::with_capacity(seeds.len());
                for seed in seeds {
                    numbers.push(number(seed)?);
                }
                made(StateValue::Number(scattered(numbers)))
            }
            Self::Lookup(list) => {
                let (index, among) = list.split_first()?;
                let last = among.len().checked_sub(1)?;
                // The whole part of the index, held to the first and the last: a number past them, or one too large
                // to count with, looks at the nearer end.
                let at = number(index)?.floor().clamp(0.0, last as f64) as usize;
                of(among.get(at)?)
            }
            Self::Choose(three) => {
                let [condition, then, otherwise] = &**three;
                if truth(condition)? {
                    of(then)
                } else {
                    of(otherwise)
                }
            }
            Self::Format(template, values) => {
                let mut text = String::new();
                let mut push = |words: &str| {
                    (text.len() + words.len() <= MAX_STATE_TEXT_BYTES).then(|| text.push_str(words))
                };
                let mut values = values.iter();
                for piece in template.pieces.as_ref().ok()? {
                    match piece {
                        Piece::Words(words) => push(&template.written[words.clone()])?,
                        Piece::Value => match &*of(values.next()?)? {
                            StateValue::Text(words) => push(words)?,
                            other => push(&shown(other))?,
                        },
                    }
                }
                made(StateValue::Text(text))
            }
            Self::Apply(operator, children) => match operator {
                Operator::Eq | Operator::Ne => {
                    let [one, other] = children.as_slice() else {
                        return None;
                    };
                    let (one, other) = (of(one)?, of(other)?);
                    if one.type_of() != other.type_of() {
                        return None;
                    }
                    made(StateValue::Bool(
                        same(&one, &other) == (*operator == Operator::Eq),
                    ))
                }
                Operator::Lt | Operator::Le | Operator::Gt | Operator::Ge => {
                    let [one, other] = children.as_slice() else {
                        return None;
                    };
                    let (one, other) = (number(one)?, number(other)?);
                    made(StateValue::Bool(match operator {
                        Operator::Lt => one < other,
                        Operator::Le => one <= other,
                        Operator::Gt => one > other,
                        _ => one >= other,
                    }))
                }
                Operator::And | Operator::Or => {
                    // Every one is read, so that one of no truth gives none, whichever comes first.
                    let mut all = true;
                    let mut any = false;
                    for child in children {
                        let truth = truth(child)?;
                        all &= truth;
                        any |= truth;
                    }
                    made(StateValue::Bool(if *operator == Operator::And {
                        all
                    } else {
                        any
                    }))
                }
                Operator::Min | Operator::Max => {
                    // Every one is read, so that one of no number gives none, whichever comes first.
                    let mut found: Option<f64> = None;
                    for child in children {
                        let next = number(child)?;
                        found = Some(match found {
                            None => next,
                            Some(so_far) if *operator == Operator::Min => so_far.min(next),
                            Some(so_far) => so_far.max(next),
                        });
                    }
                    made(StateValue::Number(found?))
                }
                Operator::Atan2 => {
                    let [y, x] = children.as_slice() else {
                        return None;
                    };
                    let (y, x) = (number(y)?, number(x)?);
                    // The point at the origin has no angle: 0, whatever the signs of its zeros.
                    let degrees = if y == 0.0 && x == 0.0 {
                        0.0
                    } else {
                        y.atan2(x).to_degrees()
                    };
                    made(StateValue::Number(saturated(degrees)?))
                }
                Operator::Clamp => {
                    let [one, from, to] = children.as_slice() else {
                        return None;
                    };
                    let (one, from, to) = (number(one)?, number(from)?, number(to)?);
                    made(StateValue::Number(one.max(from).min(to)))
                }
                Operator::Add | Operator::Mul => {
                    let mut total = if *operator == Operator::Add { 0.0 } else { 1.0 };
                    for child in children {
                        let next = number(child)?;
                        total = saturated(if *operator == Operator::Add {
                            total + next
                        } else {
                            total * next
                        })?;
                    }
                    made(StateValue::Number(total))
                }
                Operator::Sub | Operator::Div | Operator::Mod => {
                    let [one, other] = children.as_slice() else {
                        return None;
                    };
                    let (one, other) = (number(one)?, number(other)?);
                    made(StateValue::Number(saturated(match operator {
                        Operator::Sub => one - other,
                        _ if other == 0.0 => 0.0,
                        Operator::Div => one / other,
                        _ => one.rem_euclid(other),
                    })?))
                }
            },
        }
    }
}

/// `number` as a step of an expression's arithmetic gives it: past the largest number a 64-bit float holds, that
/// number, of its sign, so that no infinity arises, and a comparison of it still holds; none for what is no number at
/// all, which arithmetic on numbers within that range never gives.
fn saturated(number: f64) -> Option<f64> {
    (!number.is_nan()).then(|| number.clamp(-f64::MAX, f64::MAX))
}

/// Whether two values of one type are equal, as `eq` compares them: two texts that are the same text in memory, as a
/// value compared with itself is, without comparing them byte by byte.
fn same(one: &StateValue, other: &StateValue) -> bool {
    match (one, other) {
        (StateValue::Text(one), StateValue::Text(other)) => {
            std::ptr::eq(one.as_str(), other.as_str()) || one == other
        }
        _ => one == other,
    }
}

/// Where a part of an expression is, as a message says it after what it is: nothing for the whole of it.
fn place(at: &str) -> String {
    if at.is_empty() {
        String::new()
    } else {
        format!(" at `{at}`")
    }
}

/// Values of a type, as a message says what an operator takes.
fn plural(of: StateType) -> &'static str {
    match of {
        StateType::Number => "numbers",
        StateType::Bool => "true or false",
        StateType::Text => "text",
    }
}

/// A format's template in its parts, in order: its words, each a range of its bytes, with `{{` and `}}` read as a
/// brace, and each `{}`, where a value goes; or why it does not read, a brace alone.
fn template_pieces(template: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    // Where the words not yet taken start. A brace is one byte.
    let mut start = 0;
    let mut chars = template.char_indices().peekable();
    while let Some((at, next)) = chars.next() {
        match (next, chars.peek().map(|(_, after)| after)) {
            ('{', Some('{')) | ('}', Some('}')) => {
                chars.next();
                pieces.push(Piece::Words(start..at + 1));
                start = at + 2;
            }
            ('{', Some('}')) => {
                chars.next();
                if start < at {
                    pieces.push(Piece::Words(start..at));
                }
                pieces.push(Piece::Value);
                start = at + 2;
            }
            ('{', _) => return Err("has a `{` that neither `}` nor another `{` follows".to_owned()),
            ('}', _) => {
                return Err("has a `}` that no `{` comes before nor another `}` follows".to_owned());
            }
            _ => {}
        }
    }
    if start < template.len() {
        pieces.push(Piece::Words(start..template.len()));
    }
    Ok(pieces)
}

impl Serialize for Expression {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        /// A format's list: its template, then its values.
        struct FormatList<'a>(&'a str, &'a [Expression]);

        impl Serialize for FormatList<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut list = serializer.serialize_seq(Some(1 + self.1.len()))?;
                list.serialize_element(self.0)?;
                for value in self.1 {
                    list.serialize_element(value)?;
                }
                list.end()
            }
        }

        let key = match self.key() {
            Some(key) => key,
            None => {
                let Self::Literal(literal) = self else {
                    unreachable!("only a literal has no key")
                };
                return literal.serialize(serializer);
            }
        };
        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Literal(_) => {}
            Self::Value(name) | Self::Clock(name) | Self::Playing(name) | Self::Sounding(name) => {
                map.serialize_entry(key, name)?;
            }
            Self::Held(name) => map.serialize_entry(key, name)?,
            Self::Apply(_, children) | Self::Lookup(children) | Self::Random(children) => {
                map.serialize_entry(key, children)?;
            }
            Self::Not(child) | Self::Of(_, child) => map.serialize_entry(key, child)?,
            Self::Choose(three) => map.serialize_entry(key, &three[..])?,
            Self::Format(template, values) => {
                map.serialize_entry(key, &FormatList(template.as_str(), values))?;
            }
        }
        map.end()
    }
}

/// Read by what the JSON is, with no copy first: a literal as it is, an object by its one key.
impl<'de> Deserialize<'de> for Expression {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ExpressionVisitor)
    }
}

struct ExpressionVisitor;

impl<'de> Visitor<'de> for ExpressionVisitor {
    type Value = Expression;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(AN_EXPRESSION)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Expression, E> {
        Ok(Expression::Literal(StateValue::Bool(value)))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Expression, E> {
        Ok(Expression::Literal(StateValue::Number(value as f64)))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Expression, E> {
        Ok(Expression::Literal(StateValue::Number(value as f64)))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Expression, E> {
        if value.is_finite() {
            Ok(Expression::Literal(StateValue::Number(value)))
        } else {
            Err(E::custom(format!(
                "{AN_EXPRESSION}, and a number is finite"
            )))
        }
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Expression, E> {
        Ok(Expression::Literal(StateValue::Text(value.to_owned())))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Expression, E> {
        Ok(Expression::Literal(StateValue::Text(value)))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Expression, E> {
        Err(E::custom(format!("{AN_EXPRESSION}, not null")))
    }

    fn visit_none<E: de::Error>(self) -> Result<Expression, E> {
        self.visit_unit()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<Expression, A::Error> {
        Err(de::Error::custom(format!("{AN_EXPRESSION}, not an array")))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Expression, A::Error> {
        let Some(key) = map.next_key::<String>()? else {
            return Err(de::Error::custom(format!(
                "{AN_EXPRESSION}, and this object names none"
            )));
        };
        let list = |list: Vec<Expression>, takes: Count| -> Result<Vec<Expression>, A::Error> {
            if takes.fits(list.len()) {
                Ok(list)
            } else {
                Err(de::Error::custom(format!(
                    "`{key}` takes {} expressions in a list, and this one has {}",
                    takes.said(),
                    list.len()
                )))
            }
        };
        let expression = match key.as_str() {
            "value" => Expression::Value(map.next_value()?),
            "clock" => Expression::Clock(map.next_value()?),
            "playing" => Expression::Playing(map.next_value()?),
            "sounding" => Expression::Sounding(map.next_value()?),
            "held" => Expression::Held(map.next_value()?),
            "not" => Expression::Not(Box::new(map.next_value()?)),
            // The place it looks at, then what it looks among: one or more.
            "lookup" => Expression::Lookup(list(map.next_value()?, Count::TwoOrMore)?),
            "random" => Expression::Random(list(map.next_value()?, Count::OneOrMore)?),
            "choose" => {
                let three = list(map.next_value()?, Count::Three)?;
                let three: [Expression; 3] = three
                    .try_into()
                    .map_err(|_| de::Error::custom("`choose` takes three expressions"))?;
                Expression::Choose(Box::new(three))
            }
            "format" => {
                let mut values: Vec<Expression> = map.next_value()?;
                let template = match (!values.is_empty()).then(|| values.remove(0)) {
                    Some(Expression::Literal(StateValue::Text(template))) => template,
                    _ => {
                        return Err(de::Error::custom(
                            "`format` takes a list that starts with its template, a string, with `{}` where each \
                             value after it goes",
                        ));
                    }
                };
                Expression::Format(Template::new(template), values)
            }
            name => match (Operator::named(name), Function::named(name)) {
                (Some(operator), _) => {
                    Expression::Apply(operator, list(map.next_value()?, operator.count())?)
                }
                (None, Some(function)) => Expression::Of(function, Box::new(map.next_value()?)),
                (None, None) => {
                    return Err(de::Error::unknown_field(name, &Expression::OPERATORS));
                }
            },
        };
        if let Some(more) = map.next_key::<String>()? {
            return Err(de::Error::custom(format!(
                "an expression's object names one operator, and this one `{key}` and `{more}`: write each as an \
                 expression of its own"
            )));
        }
        Ok(expression)
    }
}

/// An item's or a layout node's live properties, `live` on the wire: each property it gives as an expression, which
/// the board's values decide as the board is drawn, in place of what the item says without it. Every item may give
/// `shown`, `title`, `caption` and `mark`, and its clip edges; a control `enabled` and `label` as well; a text `text`,
/// and a Markdown `markdown` ([`Live::of_kind`]). A layout's node gives `shown` alone.
///
/// The clip edges (canvas #24) are the first numbers among them: each a fraction of the item's own box, the box a mark
/// frames, from its left or its top, from 0 to 1. The item is drawn only inside them, its title and caption with it,
/// and nothing of it outside them takes the pointer. A value outside 0 to 1 counts as the nearer end, and no value as
/// the edge of the box itself, 0 for `clip_left` and `clip_top` and 1 for `clip_right` and `clip_bottom`, which cuts
/// nothing on its side, so that a marked item's frame round its box still shows there; a left edge at or past the
/// right one, or a top at or past the bottom, leaves nothing drawn. So an image over another, its
/// `clip_left` following a value, wipes from the one to the other.
///
/// ```json
/// {"shown": {"value": "advanced"}, "caption": {"format": ["{} of {}", {"value": "done"}, 10]}}
/// {"clip_left": {"value": "wipe"}}
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    /// Whether it is drawn: true or false. One not drawn takes no room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<Expression>,
    /// Whether a control takes input: true or false. One not enabled is drawn greyed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<Expression>,
    /// The heading above the item: text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Expression>,
    /// The line below the item: text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Expression>,
    /// Whether the item is marked, framed for the person to see: true or false, in place of its `mark`
    /// ([`Item::mark`](crate::Item::mark)). One that gives no value marks nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Expression>,
    /// A control's words: text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Expression>,
    /// What a text item shows: text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Expression>,
    /// What a Markdown item renders: text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<Expression>,
    /// The left edge the item is drawn within: a number, a fraction of its box from its left, 0 when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_left: Option<Expression>,
    /// The top edge the item is drawn within: a number, a fraction of its box from its top, 0 when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_top: Option<Expression>,
    /// The right edge the item is drawn within: a number, a fraction of its box from its left, 1 when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_right: Option<Expression>,
    /// The bottom edge the item is drawn within: a number, a fraction of its box from its top, 1 when it gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_bottom: Option<Expression>,
}

impl Live {
    /// Every live property, in the order `describe` lists them.
    pub const PROPERTIES: [&'static str; 12] = [
        "shown",
        "enabled",
        "title",
        "caption",
        "mark",
        "label",
        "text",
        "markdown",
        "clip_left",
        "clip_top",
        "clip_right",
        "clip_bottom",
    ];

    /// The clip edges every item may give (canvas #24), in their order among [`Live::PROPERTIES`]: the numbers among
    /// its properties.
    pub const CLIP_EDGES: [&'static str; 4] =
        ["clip_left", "clip_top", "clip_right", "clip_bottom"];

    /// Whether it gives no property.
    pub fn is_empty(&self) -> bool {
        self.given().is_empty()
    }

    /// Each property it gives, with its expression, in the order of [`Live::PROPERTIES`].
    pub fn given(&self) -> Vec<(&'static str, &Expression)> {
        [
            ("shown", &self.shown),
            ("enabled", &self.enabled),
            ("title", &self.title),
            ("caption", &self.caption),
            ("mark", &self.mark),
            ("label", &self.label),
            ("text", &self.text),
            ("markdown", &self.markdown),
            ("clip_left", &self.clip_left),
            ("clip_top", &self.clip_top),
            ("clip_right", &self.clip_right),
            ("clip_bottom", &self.clip_bottom),
        ]
        .into_iter()
        .filter_map(|(property, given)| Some((property, given.as_ref()?)))
        .collect()
    }

    /// The type of the property `property`: true or false for `shown`, `enabled` and `mark`, a number for the clip
    /// edges, text for the rest.
    pub fn type_of(property: &str) -> StateType {
        match property {
            "shown" | "enabled" | "mark" => StateType::Bool,
            "clip_left" | "clip_top" | "clip_right" | "clip_bottom" => StateType::Number,
            _ => StateType::Text,
        }
    }

    /// The live properties an item of the kind `kind` has: `shown`, `title`, `caption` and `mark`, and the clip edges,
    /// with `enabled` and `label` for a control, `text` for a text and `markdown` for a Markdown.
    pub fn of_kind(kind: &str) -> Vec<&'static str> {
        let mut own = vec!["shown", "title", "caption", "mark"];
        own.extend(Self::CLIP_EDGES);
        match kind {
            "text" => own.push("text"),
            "markdown" => own.push("markdown"),
            kind if crate::Control::KINDS.contains(&kind) => own.extend(["enabled", "label"]),
            _ => {}
        }
        Self::PROPERTIES
            .into_iter()
            .filter(|property| own.contains(property))
            .collect()
    }

    /// Whether it keeps its own rules on an item of the kind `kind`, whatever the board declares: each property one
    /// the kind has ([`Live::of_kind`]), [`Code::BadContent`] otherwise, and each expression as [`Expression::check`]
    /// checks it. The failure names the property, as `live.label: ...`.
    pub fn check(&self, kind: &str) -> Result<(), Failure> {
        let own = Self::of_kind(kind);
        for (property, expression) in self.given() {
            if !own.contains(&property) {
                return Err(Failure::new(
                    Code::BadContent,
                    format!(
                        "a {kind} item has no live property `{property}`; its live properties are {}",
                        own.join(", ")
                    ),
                    "leave the property out of the item's `live`, or give it on an item of a kind that has it; \
                     `canvas kinds <kind>` gives a kind's own live properties, and `canvas kinds live` those every \
                     kind has",
                ));
            }
            expression.check().map_err(|failure| Failure {
                message: format!("live.{property}: {}", failure.message),
                ..failure
            })?;
        }
        Ok(())
    }

    /// The names of the board's state its expressions read, in the order of its properties.
    pub fn names(&self) -> Vec<&Id> {
        self.given()
            .into_iter()
            .flat_map(|(_, expression)| expression.names())
            .collect()
    }
}

/// The failure of the expression `expression` of the property `property`, of its type ([`Live::type_of`]), with the
/// board's state as `declared` gives it ([`Expression::type_in`]); none when it fits.
pub fn live_failure(
    property: &str,
    expression: &Expression,
    declared: &dyn Fn(&Id) -> Option<Option<StateType>>,
) -> Option<Failure> {
    let needs = Live::type_of(property);
    match expression.type_in(declared) {
        Err(failure) => Some(failure),
        Ok(Some(gives)) if gives != needs => Some(Failure::new(
            Code::BadDocument,
            format!(
                "`{property}` is {}, and its expression gives {}",
                needs.a_value(),
                gives.a_value()
            ),
            format!(
                "give `{property}` an expression that gives {}: `choose`, a comparison, `and`, `or` and `not` give \
                 true or false, `format` gives text, and the arithmetic numbers",
                needs.a_value()
            ),
        )),
        Ok(_) => None,
    }
}

/// The failure of the `set` of `name`, of the type `declared`, to the expression `expression`, with the board's state
/// as `types` gives it ([`Expression::type_in`]); none when it fits.
pub fn set_failure(
    name: &Id,
    declared: StateType,
    expression: &Expression,
    types: &dyn Fn(&Id) -> Option<Option<StateType>>,
) -> Option<Failure> {
    match expression.type_in(types) {
        Err(failure) => Some(failure),
        Ok(Some(gives)) if gives != declared => Some(Failure::new(
            Code::BadDocument,
            format!(
                "the `set` names `{name}`, which is {}, and the expression it sets it to gives {}",
                declared.a_value(),
                gives.a_value()
            ),
            format!(
                "set `{name}` to an expression that gives {}: a name keeps the type of its starting value",
                declared.a_value()
            ),
        )),
        Ok(_) => None,
    }
}

/// The failure of the expression a `clock` action seeks to, which gives a number of beats, with the board's state as
/// `types` gives it ([`Expression::type_in`]); none when it fits.
pub fn seek_failure(
    expression: &Expression,
    types: &dyn Fn(&Id) -> Option<Option<StateType>>,
) -> Option<Failure> {
    match expression.type_in(types) {
        Err(failure) => Some(failure),
        Ok(Some(gives)) if gives != StateType::Number => Some(Failure::new(
            Code::BadDocument,
            format!(
                "a `clock` action seeks to a number of beats, and its expression gives {}",
                gives.a_value()
            ),
            "seek to an expression of numbers, such as {\"add\": [{\"clock\": \"song\"}, 4]}",
        )),
        Ok(_) => None,
    }
}

/// The problems of a document's live properties with its state, each at its place: each expression of an item's
/// `live` must name values the document's `state` declares, of the types its operators take, and give its property's
/// type ([`live_failure`]), at `items[<index>].live.<property>`; and so must each layout node's `shown`, told at
/// `layout` with the node's place. `items` are the document's items that have no problem of their own, each with its
/// place among the document's items, its id and its `live`; `declared` gives the type of a name's starting value, as
/// for [`action_problems`](crate::action_problems). A layout past [`MAX_LAYOUT_NODES`] is not read, nor an expression
/// of a node that breaks its own rules, as each is a problem of its own. The canvas and the command line check a
/// document with it last, after [`action_problems`](crate::action_problems), so that both tell the same problems in
/// the same order.
pub fn live_problems<'a>(
    items: impl IntoIterator<Item = (usize, &'a Id, &'a Live)>,
    layout: Option<&Node>,
    declared: impl Fn(&Id) -> Option<Option<StateType>>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (index, id, live) in items {
        for (property, expression) in live.given() {
            if let Some(failure) = live_failure(property, expression, &declared) {
                problems.push(Problem::new(
                    format!("items[{index}].live.{property}"),
                    Some(id),
                    failure,
                ));
            }
        }
    }
    if let Some(layout) = layout
        && layout.nodes() <= MAX_LAYOUT_NODES
    {
        layout.walk("layout", &mut |place, node| {
            if let Some(shown) = &node.live.shown
                && shown.check().is_ok()
                && let Some(failure) = live_failure("shown", shown, &declared)
            {
                problems.push(Problem::new("layout", None, node_failure(place, failure)));
            }
        });
    }
    problems
}

/// `failure`, of the live property of the layout's node at `place`, said as of that node.
pub(crate) fn node_failure(place: &str, failure: Failure) -> Failure {
    Failure {
        message: format!("the node at {place}: live.shown: {}", failure.message),
        ..failure
    }
}

/// What holds expressions on a board, as [`past_board_cap`] counts them: an item, with the `set`s of its `do`, of its
/// links' actions and its live properties; the layout, with its nodes' `shown`; or the `set`s of the actions of a key
/// or of a `when`.
#[derive(Debug, Clone, Copy)]
pub enum Holder<'a> {
    /// An item's `do`, its other lists of actions, its links' and a scene's nodes' ([`Lists`]), and its `live`.
    Item(&'a [Action], Lists<'a>, &'a Live),
    /// A board's layout.
    Layout(&'a Node),
    /// The actions of a key or of a `when`.
    Actions(&'a [Action]),
    /// A clock's tempo, and its cues' actions (canvas #49).
    Clock(&'a Clock),
}

impl<'a> Holder<'a> {
    /// The operators its expressions use, by their keys on the wire ([`Expression::key`]), each once, in the order
    /// they are met (canvas #85): what the command line holds against the operators a running canvas describes, to
    /// say which of them an older canvas lacks. An expression that breaks its own rules is passed over, as it is a
    /// problem of its own.
    pub fn operators(self) -> Vec<&'static str> {
        let mut found = Vec::new();
        self.each(&mut |_, expression| expression.collect_keys(&mut found));
        found
    }

    /// Meets each expression it holds that keeps its own rules, in its order, with what makes its place in it: as
    /// `do[0].set.count`, then as `links.open[0].set.count`, then as `live.title`, in an item; the node's place, as
    /// `layout.column[2]`, in a layout; as `[0].set.count` in a list of actions. A list of actions past
    /// [`MAX_ACTIONS`] holds none here, nor a layout past [`MAX_LAYOUT_NODES`], nor does an expression that breaks its
    /// own rules: each is a problem of its own.
    fn each(self, found: &mut dyn FnMut(&dyn Fn() -> String, &'a Expression)) {
        type Found<'f, 'a> = &'f mut dyn FnMut(&dyn Fn() -> String, &'a Expression);
        fn sets<'a>(at: &str, actions: &'a [Action], found: Found<'_, 'a>) {
            if actions.len() > MAX_ACTIONS {
                return;
            }
            for (index, action) in actions.iter().enumerate() {
                for (name, expression) in action.expressions() {
                    if expression.check().is_ok() {
                        found(&|| format!("{at}[{index}].set.{name}"), expression);
                    }
                }
                if let Some(seek) = action.seek()
                    && seek.check().is_ok()
                {
                    found(&|| format!("{at}[{index}].seek"), seek);
                }
            }
        }
        match self {
            Self::Item(actions, lists, live) => {
                sets("do", actions, found);
                for (place, actions) in lists.each() {
                    sets(&place, actions, found);
                }
                for (property, expression) in live.given() {
                    if expression.check().is_ok() {
                        found(&|| format!("live.{property}"), expression);
                    }
                }
            }
            Self::Layout(layout) => {
                if layout.nodes() <= MAX_LAYOUT_NODES {
                    layout.walk("layout", &mut |place, node| {
                        if let Some(shown) = &node.live.shown
                            && shown.check().is_ok()
                        {
                            found(&|| place.to_owned(), shown);
                        }
                    });
                }
            }
            Self::Actions(actions) => sets("", actions, found),
            Self::Clock(clock) => {
                if let Some(tempo) = &clock.tempo
                    && !matches!(tempo, Expression::Literal(_))
                    && tempo.check().is_ok()
                {
                    found(&|| "tempo".to_owned(), tempo);
                }
                if clock.cues.len() <= MAX_CUES {
                    for (index, cue) in clock.cues.iter().enumerate() {
                        sets(&format!("cues[{index}].do"), &cue.actions, found);
                    }
                }
            }
        }
    }

    /// How many nodes the expressions it holds have together, as [`past_board_cap`] counts them.
    pub fn nodes(self) -> usize {
        let mut nodes = 0;
        self.each(&mut |_, expression| nodes += expression.nodes());
        nodes
    }
}

/// The expression that takes a board's expressions past [`MAX_BOARD_EXPRESSION_NODES`] together
/// ([`past_board_cap`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PastCap {
    /// The position of its holder among those counted.
    pub holder: usize,
    /// Its place in its holder: as `do[0].set.count` or `live.title` in an item, as `layout.column[2]` in a layout,
    /// and as `[0].set.count` in a list of actions.
    pub at: String,
    /// What is told of it, [`Code::TooLarge`]: how many nodes the board's expressions hold together, and the cap;
    /// in a layout, said as of its node, as `the node at layout.column[2]: live.shown: ...`.
    pub failure: Failure,
}

/// The expression that takes a board's expressions past [`MAX_BOARD_EXPRESSION_NODES`] together, when they pass it:
/// those `holders` hold, counted in their order after `before` nodes held elsewhere, each that keeps its own rules
/// ([`Holder`]). None while they keep within it, and none when `holders` hold no expression: what passes it then is
/// held elsewhere. The canvas and the command line count a document's expressions in its order
/// ([`board_expression_problem`]), and the canvas counts those a patch brings after those it leaves as they were, so
/// that what it tells is something the patch brings.
pub fn past_board_cap(before: usize, holders: &[Holder<'_>]) -> Option<PastCap> {
    let total = before + holders.iter().map(|holder| holder.nodes()).sum::<usize>();
    if total <= MAX_BOARD_EXPRESSION_NODES {
        return None;
    }
    let mut counted = before;
    let mut past = None;
    for (index, holder) in holders.iter().enumerate() {
        holder.each(&mut |at, expression| {
            if past.is_none() {
                counted += expression.nodes();
                if counted > MAX_BOARD_EXPRESSION_NODES {
                    past = Some((index, at(), expression.nodes()));
                }
            }
        });
        if past.is_some() {
            break;
        }
    }
    let (holder, at, nodes) = past?;
    let failure = Failure::new(
        Code::TooLarge,
        format!(
            "the board's expressions hold {total} nodes together, past the {MAX_BOARD_EXPRESSION_NODES} a board's \
             expressions hold, and this one, of {nodes}, takes them past it"
        ),
        "compute less on one board: what several expressions repeat can be worked out once, by a `when` that `set`s \
         a value to it, which they then name; or put some of the items on a board of their own",
    );
    let failure = match holders[holder] {
        Holder::Layout(_) => node_failure(&at, failure),
        _ => failure,
    };
    Some(PastCap {
        holder,
        at,
        failure,
    })
}

/// The problem of a document whose expressions pass [`MAX_BOARD_EXPRESSION_NODES`] together ([`past_board_cap`]),
/// counted in the document's order: each item's `do`, `links` and `live`, the layout's nodes, each key's actions and
/// each `when`'s, then each clock's tempo and its cues' actions. It is told at the place of the expression that takes
/// them past it, such as `items[3].live.title`, `keys.Enter[0].set.total`, `when[1].do[0].set.sum` or
/// `clocks.song.cues[0].do[0].seek`, and at `layout` for a node's, whose place its message says.
/// `items` are the document's items that have no problem of their own, each with its place among the document's items,
/// its id, its `do`, its `links` and its `live`; keys and whens past their caps are problems of their own
/// ([`doing_problems`](crate::doing_problems)), and are not counted. The canvas and the command line check a document
/// with it last, after [`live_problems`], so that both tell the same problems in the same order.
pub fn board_expression_problem<'a, L: Into<Lists<'a>>>(
    items: impl IntoIterator<Item = (usize, &'a Id, &'a [Action], L, &'a Live)>,
    layout: Option<&'a Node>,
    keys: &'a Keys,
    when: &'a [When],
    clocks: &'a Clocks,
) -> Option<Problem> {
    /// Where a holder is in the document.
    enum Whose<'a> {
        Item(usize, &'a Id),
        Layout,
        Key(&'a str),
        When(usize),
        Clock(&'a Id),
    }
    let mut holders = Vec::new();
    let mut whose = Vec::new();
    for (index, id, actions, lists, live) in items {
        holders.push(Holder::Item(actions, lists.into(), live));
        whose.push(Whose::Item(index, id));
    }
    if let Some(layout) = layout {
        holders.push(Holder::Layout(layout));
        whose.push(Whose::Layout);
    }
    if keys.0.len() <= MAX_KEYS {
        for (key, actions) in &keys.0 {
            holders.push(Holder::Actions(actions));
            whose.push(Whose::Key(key));
        }
    }
    if when.len() <= MAX_WHENS {
        for (index, follows) in when.iter().enumerate() {
            holders.push(Holder::Actions(&follows.actions));
            whose.push(Whose::When(index));
        }
    }
    if clocks.0.len() <= MAX_CLOCKS {
        for (name, clock) in &clocks.0 {
            holders.push(Holder::Clock(clock));
            whose.push(Whose::Clock(name));
        }
    }
    let PastCap {
        holder,
        at,
        failure,
    } = past_board_cap(0, &holders)?;
    Some(match whose[holder] {
        Whose::Item(index, id) => Problem::new(format!("items[{index}].{at}"), Some(id), failure),
        Whose::Layout => Problem::new("layout", None, failure),
        Whose::Key(key) => Problem::new(format!("keys.{key}{at}"), None, failure),
        Whose::When(index) => Problem::new(format!("when[{index}].do{at}"), None, failure),
        Whose::Clock(name) => Problem::new(format!("clocks.{name}.{at}"), None, failure),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Links;
    use crate::State;

    fn read(wire: serde_json::Value) -> Result<Expression, String> {
        let read =
            serde_json::from_value::<Expression>(wire.clone()).map_err(|error| error.to_string());
        if let Ok(expression) = &read {
            // From text as well as from a value.
            let from_text: Expression = serde_json::from_str(&wire.to_string()).unwrap();
            assert_eq!(&from_text, expression);
        }
        read
    }

    fn round_trip(wire: serde_json::Value) -> Expression {
        let expression = read(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        assert_eq!(serde_json::to_value(&expression).unwrap(), wire);
        expression
    }

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// The state of the tests: a number, true or false, and text.
    fn state() -> State {
        State::from([
            (id("count"), StateValue::Number(3.0)),
            (id("half"), StateValue::Number(0.5)),
            (id("on"), StateValue::Bool(true)),
            (id("name"), StateValue::Text("Ada".into())),
            (id("empty"), StateValue::Text(String::new())),
        ])
    }

    fn eval(wire: serde_json::Value) -> Option<StateValue> {
        let state = state();
        round_trip(wire).eval(&|name| state.get(name))
    }

    fn type_of(wire: serde_json::Value) -> Result<Option<StateType>, Failure> {
        let state = state();
        read(wire)
            .unwrap()
            .type_in(&|name| state.get(name).map(|value| Some(value.type_of())))
    }

    #[test]
    fn each_operator_reads_back_as_it_was_written() {
        let samples = [
            json!(1),
            json!(0.5),
            json!(true),
            json!("words"),
            json!({"value": "count"}),
            json!({"eq": [{"value": "name"}, "Ada"]}),
            json!({"ne": [1, 2]}),
            json!({"lt": [1, 2]}),
            json!({"le": [1, 2]}),
            json!({"gt": [1, 2]}),
            json!({"ge": [1, 2]}),
            json!({"and": [true, false, true]}),
            json!({"or": [true, false]}),
            json!({"not": {"value": "on"}}),
            json!({"add": [1, 2, 3]}),
            json!({"sub": [1, 2]}),
            json!({"mul": [2, 3]}),
            json!({"div": [1, 2]}),
            json!({"mod": [5, 2]}),
            json!({"choose": [true, "yes", "no"]}),
            json!({"format": ["{} of {}", 1, 2]}),
            json!({"clock": "song"}),
            json!({"playing": "song"}),
            json!({"sounding": "chime"}),
            json!({"abs": -2}),
            json!({"floor": 2.5}),
            json!({"round": 2.5}),
            json!({"sqrt": 9}),
            json!({"sin": {"value": "count"}}),
            json!({"cos": 60}),
            json!({"atan2": [1, 1]}),
            json!({"min": [3, 1, 2]}),
            json!({"max": [3, 1]}),
            json!({"clamp": [5, 0, 3]}),
            json!({"lookup": [1, "a", "b", "c"]}),
            json!({"len": {"value": "name"}}),
            json!({"random": [{"value": "count"}]}),
            json!({"random": [1, 2, 3]}),
            json!({"held": "W"}),
        ];
        let mut keys = vec![];
        for sample in samples {
            let read = round_trip(sample);
            if let Some(key) = read.key()
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
        let mut operators = Expression::OPERATORS.to_vec();
        operators.sort_unstable();
        keys.sort_unstable();
        assert_eq!(keys, operators, "every operator has a sample");
        // A whole number written with a point is written without it.
        assert_eq!(
            serde_json::to_value(read(json!({"add": [1.0, 2]})).unwrap()).unwrap(),
            json!({"add": [1, 2]})
        );
    }

    #[test]
    fn an_expression_of_another_shape_does_not_read_and_says_why() {
        for (wrong, says) in [
            (json!(null), "not null"),
            (json!([1, 2]), "not an array"),
            (json!({}), "this object names none"),
            (
                json!({"plus": [1, 2]}),
                "unknown field `plus`, expected one of `value`",
            ),
            (
                json!({"add": [1, 2], "sub": [1, 2]}),
                "names one operator, and this one `add` and `sub`",
            ),
            (
                json!({"add": [1]}),
                "`add` takes two or more expressions in a list, and this one has 1",
            ),
            (
                json!({"sub": [1, 2, 3]}),
                "`sub` takes two expressions in a list, and this one has 3",
            ),
            (json!({"eq": [1]}), "`eq` takes two"),
            (json!({"and": [true]}), "`and` takes two or more"),
            (json!({"choose": [true, 1]}), "`choose` takes three"),
            (json!({"format": []}), "starts with its template, a string"),
            (
                json!({"format": [1, 2]}),
                "starts with its template, a string",
            ),
            (json!({"value": "a b"}), "not ' '"),
            (json!({"value": 3}), "invalid type"),
            (json!({"add": 3}), "invalid type"),
            (json!({"not": [true]}), "not an array"),
            (json!({"sin": [90]}), "not an array"),
            (json!({"min": [1]}), "`min` takes two or more"),
            (
                json!({"atan2": [1, 2, 3]}),
                "`atan2` takes two expressions in a list, and this one has 3",
            ),
            (
                json!({"clamp": [1, 2]}),
                "`clamp` takes three expressions in a list, and this one has 2",
            ),
            (
                json!({"lookup": [1]}),
                "`lookup` takes two or more expressions in a list, and this one has 1",
            ),
            (
                json!({"random": []}),
                "`random` takes one or more expressions in a list, and this one has 0",
            ),
            (json!({"random": 3}), "invalid type"),
            (json!({"held": 3}), "invalid type"),
        ] {
            let error = read(wrong.clone()).unwrap_err();
            assert!(error.contains(says), "{wrong}: {error}");
        }
    }

    #[test]
    fn each_operator_takes_and_gives_its_types() {
        for (wire, gives) in [
            (json!(1), StateType::Number),
            (json!("a"), StateType::Text),
            (json!({"value": "on"}), StateType::Bool),
            (json!({"eq": [{"value": "name"}, "Ada"]}), StateType::Bool),
            (json!({"ne": [true, {"value": "on"}]}), StateType::Bool),
            (json!({"lt": [{"value": "count"}, 2]}), StateType::Bool),
            (json!({"and": [true, {"value": "on"}]}), StateType::Bool),
            (json!({"not": {"value": "on"}}), StateType::Bool),
            (json!({"add": [{"value": "count"}, 1]}), StateType::Number),
            (json!({"mod": [{"value": "count"}, 2]}), StateType::Number),
            (
                json!({"choose": [{"value": "on"}, 1, 2]}),
                StateType::Number,
            ),
            (
                json!({"choose": [true, "a", {"value": "name"}]}),
                StateType::Text,
            ),
            (json!({"format": ["{}", {"value": "on"}]}), StateType::Text),
            (json!({"abs": {"value": "count"}}), StateType::Number),
            (json!({"sin": {"value": "count"}}), StateType::Number),
            (json!({"len": {"value": "name"}}), StateType::Number),
            (
                json!({"min": [{"value": "count"}, 2, 3]}),
                StateType::Number,
            ),
            (json!({"atan2": [{"value": "count"}, 2]}), StateType::Number),
            (
                json!({"clamp": [{"value": "count"}, 0, 1]}),
                StateType::Number,
            ),
            (
                json!({"random": [{"value": "count"}, 2]}),
                StateType::Number,
            ),
            (
                json!({"lookup": [{"value": "count"}, "a", {"value": "name"}]}),
                StateType::Text,
            ),
            (
                json!({"lookup": [0, true, {"value": "on"}]}),
                StateType::Bool,
            ),
            (json!({"lookup": [0, 1]}), StateType::Number),
            (json!({"held": "W"}), StateType::Bool),
        ] {
            assert_eq!(type_of(wire.clone()), Ok(Some(gives)), "{wire}");
        }
        for (wire, says) in [
            (
                json!({"eq": [1, "1"]}),
                "`eq` compares two of one type, and this one a number with text",
            ),
            (
                json!({"ne": [{"value": "on"}, 0]}),
                "`ne` compares two of one type",
            ),
            (
                json!({"lt": ["a", 1]}),
                "`lt` takes numbers, and `lt[0]` gives text",
            ),
            (
                json!({"ge": [1, true]}),
                "`ge` takes numbers, and `ge[1]` gives true or false",
            ),
            (
                json!({"and": [true, 1]}),
                "`and` takes true or false, and `and[1]` gives a number",
            ),
            (json!({"or": ["x", true]}), "`or` takes true or false"),
            (
                json!({"not": 1}),
                "`not` takes true or false, and `not` gives a number",
            ),
            (
                json!({"add": [1, {"value": "name"}]}),
                "`add` takes numbers, and `add[1]` gives text",
            ),
            (json!({"div": [true, 1]}), "`div` takes numbers"),
            (
                json!({"choose": [1, 2, 3]}),
                "`choose` takes true or false first, and `choose[0]` gives a number",
            ),
            (
                json!({"choose": [true, 2, "3"]}),
                "the second gives a number and the third text",
            ),
            (
                json!({"format": ["{}", {"add": [1, {"not": 2}]}]}),
                "`not` at `format[1].add[1]` takes true or false, and `format[1].add[1].not` gives a number",
            ),
            (
                json!({"sin": "a"}),
                "`sin` takes a number, and `sin` gives text",
            ),
            (
                json!({"len": {"value": "count"}}),
                "`len` takes text, and `len` gives a number",
            ),
            (
                json!({"add": [1, {"floor": true}]}),
                "`floor` at `add[1]` takes a number, and `add[1].floor` gives true or false",
            ),
            (
                json!({"max": [1, "2"]}),
                "`max` takes numbers, and `max[1]` gives text",
            ),
            (
                json!({"clamp": [1, 0, true]}),
                "`clamp` takes numbers, and `clamp[2]` gives true or false",
            ),
            (
                json!({"random": [1, {"value": "name"}]}),
                "`random` takes numbers, and `random[1]` gives text",
            ),
            (
                json!({"lookup": ["a", 1, 2]}),
                "`lookup` takes a number first, the place it looks at, and `lookup[0]` gives text",
            ),
            (
                json!({"lookup": [0, 1, "b", 3]}),
                "`lookup` looks among expressions of one type, and `lookup[1]` gives a number and `lookup[2]` text",
            ),
        ] {
            let failure = type_of(wire.clone()).unwrap_err();
            assert_eq!(failure.code, Code::BadDocument, "{wire}");
            assert!(
                failure.message.contains(says),
                "{wire}: {}",
                failure.message
            );
        }
        let lost = type_of(json!({"add": [1, {"value": "gone"}]})).unwrap_err();
        assert_eq!(lost.code, Code::NoSuchState);
        assert_eq!(
            lost.message,
            "the expression names `gone` at `add[1]`, which the board's state does not declare"
        );
        // A name whose starting value does not read is a problem of its own: what names it has no type to tell.
        let unknown = read(json!({"choose": [{"value": "odd"}, {"value": "odd"}, 1]}))
            .unwrap()
            .type_in(&|_| Some(None));
        assert_eq!(unknown, Ok(Some(StateType::Number)));
    }

    #[test]
    fn each_operator_evaluates_with_the_boards_values() {
        let number = |number: f64| Some(StateValue::Number(number));
        let truth = |truth: bool| Some(StateValue::Bool(truth));
        let text = |text: &str| Some(StateValue::Text(text.into()));
        for (wire, gives) in [
            (json!({"value": "count"}), number(3.0)),
            (json!({"eq": [{"value": "name"}, "Ada"]}), truth(true)),
            (json!({"eq": [{"value": "count"}, 3.5]}), truth(false)),
            (json!({"ne": [{"value": "empty"}, ""]}), truth(false)),
            (json!({"lt": [{"value": "count"}, 3]}), truth(false)),
            (json!({"le": [{"value": "count"}, 3]}), truth(true)),
            (json!({"gt": [{"value": "half"}, 0]}), truth(true)),
            (json!({"ge": [2, 3]}), truth(false)),
            (json!({"and": [true, {"value": "on"}, false]}), truth(false)),
            (json!({"and": [true, {"value": "on"}]}), truth(true)),
            (json!({"or": [false, false, {"value": "on"}]}), truth(true)),
            (json!({"not": {"value": "on"}}), truth(false)),
            (json!({"add": [{"value": "count"}, 1, 0.5]}), number(4.5)),
            (json!({"sub": [1, {"value": "count"}]}), number(-2.0)),
            (
                json!({"mul": [{"value": "count"}, 2, {"value": "half"}]}),
                number(3.0),
            ),
            (json!({"div": [{"value": "count"}, 2]}), number(1.5)),
            (json!({"div": [{"value": "count"}, 0]}), number(0.0)),
            (json!({"mod": [7, 3]}), number(1.0)),
            (json!({"mod": [-1, 3]}), number(2.0)),
            (json!({"mod": [{"value": "count"}, 0]}), number(0.0)),
            (
                json!({"choose": [{"value": "on"}, "Stop", "Start"]}),
                text("Stop"),
            ),
            (
                json!({"choose": [{"not": {"value": "on"}}, "Stop", "Start"]}),
                text("Start"),
            ),
            (
                json!({"format": ["{} of {}", {"add": [{"value": "count"}, 1]}, 10]}),
                text("4 of 10"),
            ),
            (
                json!({"format": ["{} is {}", {"value": "half"}, {"value": "on"}]}),
                text("0.5 is true"),
            ),
            (
                json!({"format": ["{{{}}} {}", {"value": "name"}, {"mul": [-1, 0]}]}),
                text("{Ada} 0"),
            ),
            (json!({"format": ["}}{{"]}), text("}{")),
            (
                json!({"format": ["{}", {"div": [1, 3]}]}),
                text("0.3333333333333333"),
            ),
            (
                json!({"format": ["{}", 1e21]}),
                text("1000000000000000000000"),
            ),
            (
                json!({"abs": {"sub": [1, {"value": "count"}]}}),
                number(2.0),
            ),
            (json!({"abs": {"value": "half"}}), number(0.5)),
            (json!({"floor": 2.75}), number(2.0)),
            (json!({"floor": -2.25}), number(-3.0)),
            (json!({"round": 2.5}), number(3.0)),
            (json!({"round": -2.5}), number(-3.0)),
            (json!({"round": 2.4}), number(2.0)),
            (json!({"sqrt": 9}), number(3.0)),
            (json!({"sqrt": -9}), number(0.0)),
            // An angle is in degrees, and a multiple of 90 gives exactly 0, 1 or -1.
            (json!({"sin": 0}), number(0.0)),
            (json!({"sin": 90}), number(1.0)),
            (json!({"sin": 180}), number(0.0)),
            (json!({"sin": 270}), number(-1.0)),
            (json!({"sin": -90}), number(-1.0)),
            (json!({"sin": 450}), number(1.0)),
            (json!({"cos": 0}), number(1.0)),
            (json!({"cos": 90}), number(0.0)),
            (json!({"cos": 180}), number(-1.0)),
            (json!({"cos": -90}), number(0.0)),
            (json!({"cos": 360}), number(1.0)),
            (json!({"atan2": [0, 1]}), number(0.0)),
            (json!({"atan2": [1, 0]}), number(90.0)),
            (json!({"atan2": [0, -1]}), number(180.0)),
            (json!({"atan2": [-1, 0]}), number(-90.0)),
            (json!({"atan2": [0, 0]}), number(0.0)),
            (json!({"atan2": [{"mul": [-1, 0]}, -1]}), number(-180.0)),
            (json!({"min": [{"value": "count"}, 1, 2]}), number(1.0)),
            (json!({"max": [{"value": "count"}, 1, 2]}), number(3.0)),
            (json!({"max": [-1e308, {"value": "half"}]}), number(0.5)),
            (json!({"clamp": [{"value": "count"}, 0, 1]}), number(1.0)),
            (json!({"clamp": [-5, 0, 1]}), number(0.0)),
            (json!({"clamp": [{"value": "half"}, 0, 1]}), number(0.5)),
            // Where the second is above the third, the third.
            (json!({"clamp": [0.5, 2, 1]}), number(1.0)),
            (json!({"lookup": [0, "a", "b", "c"]}), text("a")),
            (json!({"lookup": [1.9, "a", "b", "c"]}), text("b")),
            (json!({"lookup": [2, "a", "b", "c"]}), text("c")),
            // Past its ends, the nearer end.
            (
                json!({"lookup": [{"value": "count"}, "a", "b", "c"]}),
                text("c"),
            ),
            (json!({"lookup": [-1, "a", "b", "c"]}), text("a")),
            (json!({"lookup": [-0.5, "a", "b"]}), text("a")),
            (json!({"lookup": [1e308, 10, 20]}), number(20.0)),
            (json!({"lookup": [0, {"value": "on"}]}), truth(true)),
            (json!({"len": {"value": "name"}}), number(3.0)),
            (json!({"len": {"value": "empty"}}), number(0.0)),
            // Characters, not bytes.
            (json!({"len": "né 日本"}), number(5.0)),
            // No key is held where nothing says one is.
            (json!({"held": "W"}), truth(false)),
        ] {
            assert_eq!(eval(wire.clone()), gives, "{wire}");
        }
        // Between the multiples of 90, the sine and the cosine of the angle in degrees.
        for (wire, near) in [
            (json!({"sin": 30}), 0.5),
            (json!({"cos": 60}), 0.5),
            (json!({"sin": 45}), std::f64::consts::FRAC_1_SQRT_2),
            (json!({"cos": 135}), -std::f64::consts::FRAC_1_SQRT_2),
            (json!({"atan2": [1, 1]}), 45.0),
            (json!({"atan2": [-1, -1]}), -135.0),
            (json!({"sqrt": 2}), std::f64::consts::SQRT_2),
        ] {
            let Some(StateValue::Number(gives)) = eval(wire.clone()) else {
                panic!("{wire} gives a number");
            };
            assert!((gives - near).abs() < 1e-12, "{wire}: {gives}");
        }
        // A name with none gives none.
        let state = state();
        assert_eq!(
            read(json!({"value": "gone"}))
                .unwrap()
                .eval(&|name| state.get(name)),
            None
        );
    }

    #[test]
    fn a_lookup_works_out_only_the_one_it_gives_and_copies_no_value() {
        let state = state();
        let value = |name: &Id| state.get(name);
        // The others are not read: one of them names a value the state lacks, which would give none.
        let lookup = read(json!({"lookup": [1, {"value": "gone"}, {"value": "name"}]})).unwrap();
        let Some(Cow::Borrowed(StateValue::Text(found))) = lookup.evaluate(&value) else {
            panic!("a lookup's value is borrowed");
        };
        let Some(StateValue::Text(held)) = state.get(&id("name")) else {
            unreachable!()
        };
        assert!(std::ptr::eq(found.as_str(), held.as_str()));
        // The one it looks at has no value, or its index has none: none.
        assert_eq!(
            read(json!({"lookup": [0, {"value": "gone"}, 1]}))
                .unwrap()
                .eval(&value),
            None
        );
        assert_eq!(
            read(json!({"lookup": [{"value": "gone"}, 1, 2]}))
                .unwrap()
                .eval(&value),
            None
        );
    }

    #[test]
    fn a_random_number_follows_from_its_numbers_alone_and_is_spread_evenly_from_0_up_to_1() {
        let drawn = |seeds: serde_json::Value| -> f64 {
            match eval(json!({"random": seeds})) {
                Some(StateValue::Number(number)) => number,
                other => panic!("a random number is a number: {other:?}"),
            }
        };
        // The same numbers, the same number: these never change, as a board's game would play otherwise after an
        // update.
        assert_eq!(drawn(json!([0])), drawn(json!([0])));
        assert_eq!(
            drawn(json!([{"mul": [-1, 0]}])),
            drawn(json!([0])),
            "-0 is 0"
        );
        assert_eq!(drawn(json!([{"value": "count"}])), drawn(json!([3])));
        assert_eq!(
            [
                drawn(json!([0])),
                drawn(json!([1])),
                drawn(json!([2, 3])),
                drawn(json!([0.5]))
            ]
            .map(|number| format!("{number:.12}")),
            GOLDEN
        );
        // Other numbers, and the same in another order, another number.
        assert_ne!(drawn(json!([1])), drawn(json!([2])));
        assert_ne!(drawn(json!([1, 2])), drawn(json!([2, 1])));
        assert_ne!(drawn(json!([1])), drawn(json!([1, 0])));
        // Spread evenly: of 10,000 from a count, each tenth of the range gets its share, and none is 1.
        let mut tenths = [0usize; 10];
        let mut sum = 0.0;
        for count in 0..10_000 {
            let number = drawn(json!([count]));
            assert!((0.0..1.0).contains(&number), "{count}: {number}");
            tenths[(number * 10.0) as usize] += 1;
            sum += number;
        }
        assert!(
            tenths.iter().all(|share| (900..1100).contains(share)),
            "{tenths:?}"
        );
        assert!((sum / 10_000.0 - 0.5).abs() < 0.01, "{sum}");
        // One after the other, they do not follow each other: as many rise as fall, about.
        let rises = (0..10_000)
            .filter(|count| drawn(json!([count + 1])) > drawn(json!([count])))
            .count();
        assert!((4_700..5_300).contains(&rises), "{rises}");
    }

    /// What `random` gives of `[0]`, `[1]`, `[2, 3]` and `[0.5]`, to 12 places.
    const GOLDEN: [&str; 4] = [
        "0.652448486374",
        "0.413226753873",
        "0.632513891048",
        "0.450105705403",
    ];

    #[test]
    fn held_reads_the_keys_the_pass_gives_and_names_a_key_a_board_may_ask_about() {
        let held = read(json!({"and": [{"held": "W"}, {"not": {"held": "ArrowLeft"}}]})).unwrap();
        assert_eq!(held.held_keys(), ["W", "ArrowLeft"]);
        assert_eq!(held.check(), Ok(()));
        let with = |down: &[&str]| {
            held.eval_with(&|_| None, &|_| None, &|_| None, &|key| down.contains(&key))
        };
        assert_eq!(with(&["W"]), Some(StateValue::Bool(true)));
        assert_eq!(with(&["W", "ArrowLeft"]), Some(StateValue::Bool(false)));
        assert_eq!(with(&[]), Some(StateValue::Bool(false)));
        for (key, says) in [
            (
                "Ctrl+W",
                "`held` asks about `Ctrl+W`, and it takes a key's name alone",
            ),
            ("Shift+W", "`held` asks about `Shift+W`"),
            ("w", "egui names no key `w`, which `held` asks about"),
            (
                "F5",
                "`held` asks about F5, which the canvas takes for itself",
            ),
            ("Tab", "`held` asks about Tab"),
            ("ShiftLeft", "`held` asks about ShiftLeft, a modifier key"),
            (
                "ControlRight",
                "`held` asks about ControlRight, a modifier key",
            ),
        ] {
            let failure = read(json!({"or": [false, {"held": key}]}))
                .unwrap()
                .check()
                .unwrap_err();
            assert_eq!(failure.code, Code::BadDocument, "{key}");
            assert!(
                failure.message.contains(says) && failure.message.ends_with(" at `or[1]`"),
                "{key}: {}",
                failure.message
            );
        }
        // Every key a board binds, but egui's Tab and the modifier keys, is one it may ask about.
        for key in crate::action::bindable_key_names()
            .filter(|key| *key != "Tab" && !crate::action::MODIFIER_KEYS.contains(key))
        {
            assert_eq!(read(json!({"held": key})).unwrap().check(), Ok(()), "{key}");
        }
    }

    #[test]
    fn arithmetic_past_the_largest_number_gives_that_number_of_its_sign_at_each_step() {
        let number = |number: f64| Some(StateValue::Number(number));
        for (wire, gives) in [
            (json!({"add": [1e308, 1e308]}), number(f64::MAX)),
            (json!({"add": [-1e308, -1e308]}), number(-f64::MAX)),
            (json!({"mul": [1e300, 1e300]}), number(f64::MAX)),
            (json!({"mul": [-1e300, 1e300]}), number(-f64::MAX)),
            (json!({"sub": [-1e308, 1e308]}), number(-f64::MAX)),
            (json!({"sub": [1e308, -1e308]}), number(f64::MAX)),
            (json!({"div": [1e308, 1e-10]}), number(f64::MAX)),
            (json!({"div": [-1e308, 1e-10]}), number(-f64::MAX)),
            (json!({"div": [1, 0]}), number(0.0)),
            (json!({"mod": [1e308, 0]}), number(0.0)),
            // Each step: the sum is the largest number once it passes it, and what follows counts from there.
            (
                json!({"add": [1e308, 1e308, -1e308]}),
                number(f64::MAX - 1e308),
            ),
            // A sum past the largest number still compares, as the confirmed board's budget did not.
            (
                json!({"le": [{"add": [1e308, 1e308]}, 1e308]}),
                Some(StateValue::Bool(false)),
            ),
            (
                json!({"gt": [{"mul": [1e300, 1e300]}, 1e308]}),
                Some(StateValue::Bool(true)),
            ),
        ] {
            assert_eq!(eval(wire.clone()), gives, "{wire}");
        }
    }

    #[test]
    fn a_value_compared_with_itself_is_equal_and_evaluating_copies_no_value_it_reads() {
        let long = "w".repeat(60_000);
        let state = State::from([
            (id("a"), StateValue::Text(long.clone())),
            (id("b"), StateValue::Text(long)),
            (id("c"), StateValue::Text("other".into())),
        ]);
        let value = |name: &Id| state.get(name);
        for (wire, gives) in [
            (json!({"eq": [{"value": "a"}, {"value": "a"}]}), true),
            (json!({"ne": [{"value": "a"}, {"value": "a"}]}), false),
            (json!({"eq": [{"value": "a"}, {"value": "b"}]}), true),
            (json!({"eq": [{"value": "a"}, {"value": "c"}]}), false),
            (
                json!({"eq": [{"choose": [true, {"value": "a"}, "x"]}, {"value": "a"}]}),
                true,
            ),
        ] {
            let expression = round_trip(wire.clone());
            assert_eq!(
                expression.eval(&value),
                Some(StateValue::Bool(gives)),
                "{wire}"
            );
        }
        // A value, a literal and what a `choose` chooses are the board's or the expression's own, not copies.
        let named = read(json!({"value": "a"})).unwrap();
        let Some(Cow::Borrowed(StateValue::Text(text))) = named.evaluate(&value) else {
            panic!("a value is borrowed");
        };
        let Some(StateValue::Text(held)) = state.get(&id("a")) else {
            unreachable!()
        };
        assert!(std::ptr::eq(text.as_str(), held.as_str()));
        let chosen = read(json!({"choose": [{"value": "on"}, "yes", {"value": "a"}]})).unwrap();
        let on = State::from([(id("on"), StateValue::Bool(true))]);
        assert!(matches!(
            chosen.evaluate(&|name| on.get(name)),
            Some(Cow::Borrowed(StateValue::Text(text))) if text == "yes"
        ));
        assert!(matches!(
            read(json!({"format": ["{}", "x"]}))
                .unwrap()
                .evaluate(&value),
            Some(Cow::Owned(_))
        ));
    }

    #[test]
    fn a_template_is_read_into_its_parts_once_and_reads_back_as_it_was_written() {
        for (template, values, gives) in [
            ("{{{}}} {}", json!(["Ada", 2]), "{Ada} 2"),
            ("}}{{", json!([]), "}{"),
            ("{{}}", json!([]), "{}"),
            ("a{{b}}c{}", json!([1]), "a{b}c1"),
            ("{}{}", json!(["é", "ü"]), "éü"),
            ("é {{ü}} {}", json!([true]), "é {ü} true"),
            ("", json!([]), ""),
        ] {
            let mut list = vec![json!(template)];
            list.extend(values.as_array().unwrap().iter().cloned());
            let wire = json!({ "format": list });
            let expression = round_trip(wire.clone());
            let Expression::Format(written, _) = &expression else {
                panic!("{wire}: a format");
            };
            assert_eq!(written.as_str(), template);
            assert_eq!(expression.check(), Ok(()), "{wire}");
            assert_eq!(
                eval(wire.clone()),
                Some(StateValue::Text(gives.into())),
                "{wire}"
            );
        }
        // A template that does not read still reads back as it was written, and its check says why.
        let broken = round_trip(json!({"format": ["a } {", 1]}));
        assert_eq!(broken.check().unwrap_err().code, Code::BadDocument);
        assert_eq!(broken.eval(&|_| None), None);
    }

    #[test]
    fn a_boards_expressions_keep_to_their_cap_together_and_the_one_past_it_is_told_at_its_place() {
        let no_clocks = Clocks::default();
        // 16 items, each with a `shown` of 256 nodes: 4,096, the cap.
        let big = read(json!({"and": vec![json!(true); MAX_EXPRESSION_NODES - 1]})).unwrap();
        assert_eq!(big.nodes(), MAX_EXPRESSION_NODES);
        let full = MAX_BOARD_EXPRESSION_NODES / MAX_EXPRESSION_NODES;
        let ids: Vec<Id> = (0..=full).map(|n| id(&format!("i{n}"))).collect();
        let mut lives = vec![
            Live {
                shown: Some(big),
                ..Live::default()
            };
            full
        ];
        lives.push(Live::default());
        // A `set` of 2 nodes.
        let set: Action = serde_json::from_value(json!({"set": {"on": {"not": true}}})).unwrap();
        let sets = [set];
        let none: &[Action] = &[];
        let (no_links, linked) = (Links::default(), Links(vec![(id("open"), sets.to_vec())]));
        let items = |last: &'static str| {
            let lives = &lives;
            let ids = &ids;
            let sets = &sets;
            let (no_links, linked) = (&no_links, &linked);
            (0..=full).map(move |index| {
                let actions = if index == full && last == "do" {
                    &sets[..]
                } else {
                    none
                };
                let links = if index == full && last == "links" {
                    linked
                } else {
                    no_links
                };
                (index, &ids[index], actions, links, &lives[index])
            })
        };
        let (keys, when) = (Keys::default(), Vec::new());
        assert_eq!(
            board_expression_problem(items(""), None, &keys, &when, &no_clocks),
            None,
            "at the cap"
        );

        let told = |problem: Option<Problem>| {
            let problem = problem.expect("past the cap");
            assert_eq!(problem.code, Code::TooLarge);
            (problem.at, problem.item.map(String::from), problem.message)
        };
        let past = |nodes: usize, of: usize| {
            format!(
                "the board's expressions hold {nodes} nodes together, past the 4096 a board's expressions hold, and \
                 this one, of {of}, takes them past it"
            )
        };
        assert_eq!(
            told(board_expression_problem(
                items("do"),
                None,
                &keys,
                &when,
                &no_clocks
            )),
            (
                "items[16].do[0].set.on".to_owned(),
                Some("i16".to_owned()),
                past(4098, 2)
            )
        );
        // A link's `set`s count as those of a `do`, told at the link's place.
        assert_eq!(
            told(board_expression_problem(
                items("links"),
                None,
                &keys,
                &when,
                &no_clocks
            ))
            .0,
            "items[16].links.open[0].set.on"
        );
        let layout: Node = serde_json::from_value(json!({"column": [
            {"item": "i0"},
            {"item": "i1", "live": {"shown": {"value": "on"}}}
        ]}))
        .unwrap();
        assert_eq!(
            told(board_expression_problem(
                items(""),
                Some(&layout),
                &keys,
                &when,
                &no_clocks
            )),
            (
                "layout".to_owned(),
                None,
                format!(
                    "the node at layout.column[1]: live.shown: {}",
                    past(4097, 1)
                )
            )
        );
        let bound = Keys(vec![("Enter".to_owned(), sets.to_vec())]);
        assert_eq!(
            told(board_expression_problem(
                items(""),
                None,
                &bound,
                &when,
                &no_clocks
            ))
            .0,
            "keys.Enter[0].set.on"
        );
        let follows = [When {
            changes: id("on"),
            actions: sets.to_vec(),
        }];
        assert_eq!(
            told(board_expression_problem(
                items(""),
                None,
                &keys,
                &follows,
                &no_clocks
            ))
            .0,
            "when[0].do[0].set.on"
        );
        let timed = Clocks(vec![(
            id("song"),
            Clock {
                cues: vec![crate::Cue {
                    when: crate::CueAt::At(0.0),
                    actions: sets.to_vec(),
                }],
                ..Clock::default()
            },
        )]);
        assert_eq!(
            told(board_expression_problem(
                items(""),
                None,
                &keys,
                &when,
                &timed
            ))
            .0,
            "clocks.song.cues[0].do[0].set.on"
        );
        // What is counted before the holders given takes none of their place: the first of theirs past the cap is
        // told, and none when they hold none.
        let after =
            past_board_cap(MAX_BOARD_EXPRESSION_NODES + 10, &[Holder::Actions(&sets)]).unwrap();
        assert_eq!((after.holder, after.at.as_str()), (0, "[0].set.on"));
        assert_eq!(past_board_cap(MAX_BOARD_EXPRESSION_NODES + 10, &[]), None);
        // A list past its cap is a problem of its own, and is not counted.
        let many = vec![sets[0].clone(); MAX_ACTIONS + 1];
        assert_eq!(Holder::Actions(&many).nodes(), 0);
        assert_eq!(Holder::Actions(&sets).nodes(), 2);
    }

    #[test]
    fn a_format_whose_text_passes_the_cap_of_a_value_gives_none() {
        let long = "w".repeat(MAX_STATE_TEXT_BYTES / 2 + 1);
        let state = State::from([(id("long"), StateValue::Text(long))]);
        let twice =
            read(json!({"format": ["{}{}", {"value": "long"}, {"value": "long"}]})).unwrap();
        let once = read(json!({"format": ["{}", {"value": "long"}]})).unwrap();
        assert_eq!(twice.eval(&|name| state.get(name)), None);
        assert!(once.eval(&|name| state.get(name)).is_some());
    }

    #[test]
    fn an_expression_keeps_its_caps_and_a_format_one_value_for_each_hole() {
        let deep = (1..MAX_EXPRESSION_DEPTH)
            .fold(json!({"value": "on"}), |inner, _| json!({"not": inner}));
        let deeper = json!({"not": deep.clone()});
        let wide: Vec<serde_json::Value> =
            (0..MAX_EXPRESSION_NODES - 1).map(|n| json!(n)).collect();
        let wider: Vec<serde_json::Value> = (0..MAX_EXPRESSION_NODES).map(|n| json!(n)).collect();
        assert_eq!(read(deep).unwrap().check(), Ok(()));
        assert_eq!(read(json!({"add": wide})).unwrap().check(), Ok(()));
        let long = "w".repeat(MAX_STATE_TEXT_BYTES + 1);
        for (wrong, code, says) in [
            (deeper, Code::TooLarge, "goes 17 deep, past the 16"),
            (
                json!({"add": wider}),
                Code::TooLarge,
                "has 257 nodes, past the 256",
            ),
            (
                json!({"eq": [long.clone(), ""]}),
                Code::TooLarge,
                "string at `eq[0]` holds 65537 bytes",
            ),
            (
                json!({"format": [long, 1]}),
                Code::TooLarge,
                "the template of the format holds 65537 bytes",
            ),
            (
                json!({"format": ["{} and {}", 1]}),
                Code::BadDocument,
                "has 2 `{}` and the format 1 values",
            ),
            (
                json!({"format": ["{}", 1, 2]}),
                Code::BadDocument,
                "has 1 `{}` and the format 2 values",
            ),
            (
                json!({"format": ["{", 1]}),
                Code::BadDocument,
                "has a `{` that neither",
            ),
            (
                json!({"format": ["a } b"]}),
                Code::BadDocument,
                "has a `}` that no `{`",
            ),
            (
                json!({"not": {"format": ["{} {}", 1]}}),
                Code::BadDocument,
                "the template of the format at `not` has 2",
            ),
        ] {
            let failure = read(wrong.clone()).unwrap().check().unwrap_err();
            assert_eq!(failure.code, code, "{wrong}");
            assert!(
                failure.message.contains(says),
                "{wrong}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_live_property_is_one_its_kind_has_and_reads_back_as_it_was_written() {
        let wire =
            json!({"shown": {"value": "on"}, "label": {"format": ["{} left", {"value": "count"}]}});
        let live: Live = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&live).unwrap(), wire);
        assert_eq!(live.check("button"), Ok(()));
        assert_eq!(live.names(), [&id("on"), &id("count")]);
        let failure = live.check("text").unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "a text item has no live property `label`; its live properties are shown, title, caption, mark, text, \
             clip_left, clip_top, clip_right, clip_bottom"
        );
        let clips = Live::CLIP_EDGES;
        assert_eq!(
            Live::of_kind("markdown"),
            [
                &["shown", "title", "caption", "mark", "markdown"][..],
                &clips
            ]
            .concat()
        );
        assert_eq!(
            Live::of_kind("image"),
            [&["shown", "title", "caption", "mark"][..], &clips].concat()
        );
        assert_eq!(
            Live::of_kind("field"),
            [
                &["shown", "enabled", "title", "caption", "mark", "label"][..],
                &clips
            ]
            .concat()
        );
        let broken: Live = serde_json::from_value(json!({"text": {"format": ["{}"]}})).unwrap();
        let failure = broken.check("text").unwrap_err();
        assert!(
            failure.message.starts_with("live.text: the template"),
            "{}",
            failure.message
        );
        let unknown = serde_json::from_value::<Live>(json!({"colour": "red"}))
            .unwrap_err()
            .to_string();
        assert!(
            unknown.contains("unknown field `colour`, expected one of `shown`"),
            "{unknown}"
        );
        assert!(Live::default().is_empty());
    }

    #[test]
    fn the_four_clip_edges_are_numbers_every_kind_gives_checked_as_the_other_live_properties_are_and_no_nodes()
     {
        let wire = json!({
            "clip_left": {"value": "half"},
            "clip_top": 0.25,
            "clip_right": {"sub": [1, {"value": "half"}]},
            "clip_bottom": {"choose": [{"value": "on"}, 1, 0]}
        });
        let live: Live = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&live).unwrap(), wire);
        let given: Vec<&str> = live.given().into_iter().map(|(name, _)| name).collect();
        assert_eq!(given, Live::CLIP_EDGES, "listed in their order");
        assert_eq!(&Live::PROPERTIES[8..], Live::CLIP_EDGES);
        for edge in Live::CLIP_EDGES {
            assert_eq!(Live::type_of(edge), StateType::Number, "{edge}");
        }
        for kind in crate::Content::KINDS {
            assert_eq!(live.check(kind), Ok(()), "a {kind}");
        }
        assert_eq!(live.names(), [&id("half"), &id("half"), &id("on")]);

        // An edge keeps an expression's own rules, as every live property does.
        let broken: Live =
            serde_json::from_value(json!({"clip_right": {"format": ["{} {}", 1]}})).unwrap();
        let failure = broken.check("image").unwrap_err();
        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure.message.starts_with("live.clip_right: the template"),
            "{}",
            failure.message
        );

        // It gives a number: an expression of text or of true or false is refused at its place, as a `shown` that
        // gives text is, and so is a name the state lacks.
        let state = state();
        let declared = |name: &Id| state.get(name).map(|value| Some(value.type_of()));
        let wrong: Vec<Live> = serde_json::from_value(json!([
            {"clip_left": {"value": "name"}},
            {"clip_bottom": {"value": "on"}},
            {"clip_top": {"value": "gone"}},
            {"clip_right": "words"}
        ]))
        .unwrap();
        let ids = [id("a"), id("b"), id("c"), id("d"), id("e")];
        let mut lives: Vec<(usize, &Id, &Live)> = wrong
            .iter()
            .enumerate()
            .map(|(index, live)| (index, &ids[index], live))
            .collect();
        lives.push((4, &ids[4], &live));
        let problems = live_problems(lives, None, declared);
        let told: Vec<(&str, Code)> = problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            told,
            [
                ("items[0].live.clip_left", Code::BadDocument),
                ("items[1].live.clip_bottom", Code::BadDocument),
                ("items[2].live.clip_top", Code::NoSuchState),
                ("items[3].live.clip_right", Code::BadDocument),
            ],
            "the good one has none"
        );
        assert_eq!(
            problems[0].message,
            "`clip_left` is a number, and its expression gives text"
        );
        assert_eq!(
            problems[1].message,
            "`clip_bottom` is a number, and its expression gives true or false"
        );

        // A layout's node gives `shown` alone.
        let node: Node =
            serde_json::from_value(json!({"row": [{"item": "a"}], "live": {"clip_left": 0.5}}))
                .unwrap();
        let failure = node.check().unwrap_err();
        assert_eq!(failure.code, Code::BadLayout);
        assert!(
            failure
                .message
                .contains("gives the live property `clip_left`, and a node has `shown` alone"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn each_live_property_and_each_nodes_shown_is_checked_against_the_state_at_its_place() {
        let lives: Vec<Live> = serde_json::from_value(json!([
            {"shown": {"value": "on"}, "label": {"value": "count"}},
            {"text": {"format": ["{}", {"value": "gone"}]}, "title": "fine"},
            {"enabled": {"value": "odd"}}
        ]))
        .unwrap();
        let layout: Node = serde_json::from_value(json!({"column": [
            {"item": "a", "live": {"shown": {"value": "name"}}},
            {"row": [{"item": "b"}], "live": {"shown": {"value": "on"}}},
            {"item": "c", "live": {"shown": {"and": [{"value": "on"}, {"value": "lost"}]}}}
        ]}))
        .unwrap();
        let state = state();
        let declared = |name: &Id| {
            if name.as_str() == "odd" {
                Some(None)
            } else {
                state.get(name).map(|value| Some(value.type_of()))
            }
        };
        let ids = [id("a"), id("b"), id("c")];

        let problems = live_problems(
            [
                (0, &ids[0], &lives[0]),
                (2, &ids[1], &lives[1]),
                (3, &ids[2], &lives[2]),
            ],
            Some(&layout),
            declared,
        );

        let told: Vec<(&str, Option<&str>, Code)> = problems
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
            told,
            [
                ("items[0].live.label", Some("a"), Code::BadDocument),
                ("items[2].live.text", Some("b"), Code::NoSuchState),
                ("layout", None, Code::BadDocument),
                ("layout", None, Code::NoSuchState),
            ]
        );
        assert_eq!(
            problems[0].message,
            "`label` is text, and its expression gives a number"
        );
        assert_eq!(
            problems[2].message,
            "the node at layout.column[0]: live.shown: `shown` is true or false, and its expression gives text"
        );
        assert!(
            problems[3].message.starts_with(
                "the node at layout.column[2]: live.shown: the expression names `lost` at `and[1]`"
            ),
            "{}",
            problems[3].message
        );
        let set = read(json!({"add": [{"value": "count"}, 1]})).unwrap();
        assert_eq!(
            set_failure(&id("count"), StateType::Number, &set, &declared),
            None
        );
        let failure = set_failure(&id("name"), StateType::Text, &set, &declared).unwrap();
        assert_eq!(
            failure.message,
            "the `set` names `name`, which is text, and the expression it sets it to gives a number"
        );
    }

    #[test]
    fn a_live_mark_is_true_or_false_on_every_kind_and_on_no_layout_node() {
        let live: Live =
            serde_json::from_value(json!({"mark": {"eq": [{"value": "name"}, "Ada"]}})).unwrap();
        assert_eq!(
            serde_json::to_value(&live).unwrap(),
            json!({"mark": {"eq": [{"value": "name"}, "Ada"]}})
        );
        assert_eq!(live.given()[0].0, "mark");
        assert_eq!(Live::type_of("mark"), StateType::Bool);
        for kind in crate::Content::KINDS {
            assert_eq!(live.check(kind), Ok(()), "a {kind}");
        }
        let state = state();
        let declared = |name: &Id| state.get(name).map(|value| Some(value.type_of()));
        let text: Live = serde_json::from_value(json!({"mark": {"value": "name"}})).unwrap();
        let ids = [id("a"), id("b")];
        let problems = live_problems([(0, &ids[0], &live), (1, &ids[1], &text)], None, declared);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].at, "items[1].live.mark");
        assert_eq!(problems[0].code, Code::BadDocument);
        assert_eq!(
            problems[0].message,
            "`mark` is true or false, and its expression gives text"
        );
        let node: Node = serde_json::from_value(
            json!({"row": [{"item": "a"}], "live": {"mark": {"value": "on"}}}),
        )
        .unwrap();
        let failure = node.check().unwrap_err();
        assert_eq!(failure.code, Code::BadLayout);
        assert!(
            failure
                .message
                .contains("gives the live property `mark`, and a node has `shown` alone"),
            "{}",
            failure.message
        );
    }
}
