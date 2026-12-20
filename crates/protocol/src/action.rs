//! What a board does by itself, with no agent attached (canvas #42): a fixed list of actions on its state, and what
//! runs them. Content is never executed: an action is data from a short list, it runs in the frame it is set off, and
//! nothing a board holds can loop.
//!
//! An action is an object of one key that names it, with what that action takes beside it ([`Action`]):
//!
//! ```json
//! {"set": {"mode": "edit", "count": {"add": [{"value": "count"}, 1]}}}
//! {"toggle": "looping"}
//! {"step": "slide", "by": 1, "min": 0, "max": 2, "wrap": true}
//! {"send": "note", "values": ["text"]}
//! ```
//!
//! Actions come in lists, run in their order, each meeting the state as the actions before it left it. Four things
//! run a list: an item's `do` ([`Item::actions`](crate::Item::actions)), as the person presses a button, presses the
//! key that sends in a field, or clicks a text, a Markdown, an image, a table, a styled text or a code view; a key the
//! document binds while its board is in front ([`Keys`]); and a value that changes, whoever changed it, which a
//! `when` of the document follows ([`When`]). A change that the actions of a `when` make sets off no `when`, so that
//! no loop can form.
//!
//! A document is checked as a whole: the shape of its keys and whens ([`doing_problems`]), and the values every
//! action and every `when` names, which its state must declare, of the type each needs, and the expressions a `set`
//! sets values to ([`Expression`]), of their names' types ([`action_problems`]). A change to a board meets them as the
//! changes before it left them: no change takes away a name one uses, or gives it another type.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use crate::clock::{Transport, check_beats};
use crate::control::write_some_number;
use crate::expression::{seek_failure, set_failure};
use crate::sound::SoundTransport;
use crate::{
    Code, Expression, Failure, Id, MAX_ACTION_NAMES, MAX_ACTIONS, MAX_KEYS, MAX_WHENS, Problem,
    StateType, StateValue,
};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

/// One action, by the key that names it: `set`, `toggle`, `step` or `send`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ActionWire", into = "ActionWire")]
pub enum Action {
    /// Set values of the board's state, each to a value of its name's type, or to an expression that gives one:
    /// `{"set": {"<name>": <value or expression>, ...}}`.
    Set(BTreeMap<Id, SetTo>),
    /// Flip a true or false value: `{"toggle": "<name>"}`.
    Toggle(Id),
    /// Add `by` to a number, kept within `min` and `max` where given, or wrapping round to the other end past one of
    /// them: `{"step": "<name>", "by": 1, "min": 0, "max": 2, "wrap": false}`. Turning a page is a step of the value a
    /// `pages` node shows.
    Step {
        /// The number.
        value: Id,
        /// What is added; 1 when not given. Finite, and not 0.
        by: Option<f64>,
        /// The lowest the number goes; no end below when not given.
        min: Option<f64>,
        /// The highest the number goes; no end above when not given.
        max: Option<f64>,
        /// Whether a step past `max` goes to `min`, and one below `min` to `max`, rather than stop at the end: it needs
        /// both.
        wrap: bool,
    },
    /// Record an event of the kind `send` for the board's agent, with `what`, and the values `values` names as they
    /// stand after the actions before it: `{"send": "<what>", "values": ["<name>", ...]}`.
    Send {
        /// What the board calls it, for the agent to tell one send from another.
        what: Id,
        /// The names of the values it carries, each once; none when not given.
        values: Vec<Id>,
    },
    /// Since 0.1.0 (canvas #49): seek the board's clock `clock` to a position, play it, pause it, or flip between the
    /// two, or seek and then play, pause or flip: `{"clock": "<name>", "transport": "play", "seek": 0}`. It needs one
    /// of `transport` and `seek`, or both.
    Clock {
        /// The clock, which the board's document declares.
        clock: Id,
        /// The position it goes to, in beats, first: a number, or an expression that gives one, within
        /// [`MAX_BEATS`](crate::clock::MAX_BEATS) either side of 0; none when not given.
        seek: Option<Expression>,
        /// Whether it plays, pauses or flips, after the seek; none when not given.
        transport: Option<Transport>,
    },
    /// Since 0.1.0 (canvas #30): play the board's sound item `sound` from the start, stop it, or flip between the two:
    /// `{"sound": "<item>", "transport": "play"}`. Nothing sounds on a board before the person allows it there: a play
    /// before that makes no sound, and the board asks the person.
    Sound {
        /// The sound item, which the board holds.
        item: Id,
        /// Whether it plays, stops or flips.
        transport: SoundTransport,
    },
}

/// What a `set` sets a value to: a value of the board's state, a number, true or false, or a string, as written; or
/// an expression, an object, which computes the value from the board's values as the action runs ([`Expression`]).
#[derive(Debug, Clone, PartialEq)]
pub enum SetTo {
    /// The value, as written.
    Value(StateValue),
    /// An expression, which gives a value of the name's type ([`set_failure`]).
    Expression(Expression),
}

impl Serialize for SetTo {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Value(value) => value.serialize(serializer),
            Self::Expression(object) => object.serialize(serializer),
        }
    }
}

/// Read as an expression is, with no copy first: a literal is the value, and anything else an expression.
impl<'de> Deserialize<'de> for SetTo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Expression::deserialize(deserializer)? {
            Expression::Literal(value) => Self::Value(value),
            expression => Self::Expression(expression),
        })
    }
}

impl Action {
    /// Every action's name, as its key writes it.
    pub const NAMES: [&'static str; 6] = ["set", "toggle", "step", "send", "clock", "sound"];

    /// Every key an action may give, as its wire form reads them: the one that names it, and what it takes beside it.
    pub const KEYS: [&'static str; 13] = [
        "set",
        "toggle",
        "step",
        "by",
        "min",
        "max",
        "wrap",
        "send",
        "values",
        "clock",
        "transport",
        "seek",
        "sound",
    ];

    /// Its name, as its key writes it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Set(_) => "set",
            Self::Toggle(_) => "toggle",
            Self::Step { .. } => "step",
            Self::Send { .. } => "send",
            Self::Clock { .. } => "clock",
            Self::Sound { .. } => "sound",
        }
    }

    /// The expression a `clock` action seeks to, when it is one rather than a number; none for every other action.
    /// It gives a number ([`seek_failure`]).
    pub fn seek(&self) -> Option<&Expression> {
        match self {
            Self::Clock {
                seek: Some(seek), ..
            } if !matches!(seek, Expression::Literal(_)) => Some(seek),
            _ => None,
        }
    }

    /// The clock a `clock` action names; none for every other action.
    pub fn clock(&self) -> Option<&Id> {
        match self {
            Self::Clock { clock, .. } => Some(clock),
            _ => None,
        }
    }

    /// The sound item a `sound` action names; none for every other action.
    pub fn sound(&self) -> Option<&Id> {
        match self {
            Self::Sound { item, .. } => Some(item),
            _ => None,
        }
    }

    /// Whether it keeps its own rules, whatever the board declares: a `set` names 1 to [`MAX_ACTION_NAMES`] values,
    /// each set to a value within its caps or to an expression that keeps its own ([`Expression::check`]); a
    /// `step`'s numbers are finite, `by` is not 0, `min` is at most `max`, and `wrap` has both; a `send` names at
    /// most [`MAX_ACTION_NAMES`] values, each once. Whether the board declares the values it names, of the types it needs
    /// ([`Action::uses`]), is checked against the board.
    pub fn check(&self) -> Result<(), Failure> {
        match self {
            Self::Set(names) => {
                if names.is_empty() {
                    return Err(Failure::new(
                        Code::BadDocument,
                        "a `set` names no value",
                        "give it one or more names, each with the value it sets, such as {\"set\": {\"mode\": \"edit\"}}",
                    ));
                }
                if names.len() > MAX_ACTION_NAMES {
                    return Err(Failure::new(
                        Code::TooLarge,
                        format!(
                            "a `set` names {} values, past the {MAX_ACTION_NAMES} one action names",
                            names.len()
                        ),
                        "split it over several `set` actions in the same list",
                    ));
                }
                for (name, to) in names {
                    match to {
                        SetTo::Value(value) => value.check(name.as_str())?,
                        SetTo::Expression(expression) => {
                            expression.check().map_err(|failure| Failure {
                                message: format!("set.{name}: {}", failure.message),
                                ..failure
                            })?;
                        }
                    }
                }
                Ok(())
            }
            Self::Toggle(_) => Ok(()),
            Self::Step {
                by, min, max, wrap, ..
            } => {
                let hint = "give `by` a number other than 0, such as 1 or -1, and `min` and `max` as numbers, `min` \
                            the lower; `wrap` needs both";
                if let Some(by) = by
                    && !(by.is_finite() && *by != 0.0)
                {
                    return Err(Failure::new(
                        Code::BadDocument,
                        format!(
                            "a `step`'s `by` is a finite number other than 0, and this one's is {by}"
                        ),
                        hint,
                    ));
                }
                for (end, given) in [("min", min), ("max", max)] {
                    if given.is_some_and(|given| !given.is_finite()) {
                        return Err(Failure::new(
                            Code::BadDocument,
                            format!("a `step`'s `{end}` is not finite"),
                            hint,
                        ));
                    }
                }
                if let (Some(min), Some(max)) = (min, max)
                    && min > max
                {
                    return Err(Failure::new(
                        Code::BadDocument,
                        format!(
                            "a `step`'s `min` is at most its `max`, and this one goes from {min} to {max}"
                        ),
                        hint,
                    ));
                }
                if *wrap && (min.is_none() || max.is_none()) {
                    return Err(Failure::new(
                        Code::BadDocument,
                        "a `step` that wraps needs both `min` and `max`, the ends it wraps round",
                        hint,
                    ));
                }
                Ok(())
            }
            Self::Send { values, .. } => {
                if values.len() > MAX_ACTION_NAMES {
                    return Err(Failure::new(
                        Code::TooLarge,
                        format!(
                            "a `send` names {} values, past the {MAX_ACTION_NAMES} one action names",
                            values.len()
                        ),
                        "send fewer values; the agent reads any other with `canvas state get`",
                    ));
                }
                let mut seen = HashSet::new();
                if let Some(twice) = values.iter().find(|name| !seen.insert(*name)) {
                    return Err(Failure::new(
                        Code::BadDocument,
                        format!("the `send` names `{twice}` twice"),
                        "name each value a send carries once",
                    ));
                }
                Ok(())
            }
            Self::Clock {
                seek, transport, ..
            } => {
                if seek.is_none() && transport.is_none() {
                    return Err(Failure::new(
                        Code::BadDocument,
                        "a `clock` action neither seeks nor plays, pauses or flips its clock",
                        "give it `transport`, \"play\", \"pause\" or \"toggle\", or `seek`, a position in beats, or both",
                    ));
                }
                match seek {
                    Some(Expression::Literal(StateValue::Number(beats))) => {
                        check_beats("seek", *beats)
                    }
                    Some(Expression::Literal(other)) => Err(Failure::new(
                        Code::BadDocument,
                        format!(
                            "a `clock` action's `seek` is a number of beats, or an expression that gives one, and \
                             this one is {}",
                            other.type_of().a_value()
                        ),
                        "seek to a number of beats, such as 0, or to an expression of numbers",
                    )),
                    Some(expression) => expression.check().map_err(|failure| Failure {
                        message: format!("seek: {}", failure.message),
                        ..failure
                    }),
                    None => Ok(()),
                }
            }
            Self::Sound { .. } => Ok(()),
        }
    }

    /// The values of the board's state it names, in its order, each with where in the action it is named and the type
    /// it needs: a value a `set` gives must be of its name's type, a `toggle` flips true or false, a `step` adds to a
    /// number, and a `send` carries a value of any type, `None`. A value set to an expression needs none here: the
    /// expression gives the type, which [`set_failure`] holds to the name's. The names the expression reads are
    /// [`Action::expressions`]'.
    pub fn uses(&self) -> Vec<Use<'_>> {
        match self {
            Self::Set(names) => names
                .iter()
                .map(|(name, to)| Use {
                    action: "set",
                    at: format!("set.{name}"),
                    name,
                    needs: match to {
                        SetTo::Value(value) => Some(value.type_of()),
                        SetTo::Expression(_) => None,
                    },
                })
                .collect(),
            Self::Toggle(name) => vec![Use {
                action: "toggle",
                at: "toggle".to_owned(),
                name,
                needs: Some(StateType::Bool),
            }],
            Self::Step { value, .. } => vec![Use {
                action: "step",
                at: "step".to_owned(),
                name: value,
                needs: Some(StateType::Number),
            }],
            Self::Send { values, .. } => values
                .iter()
                .map(|name| Use {
                    action: "send",
                    at: "values".to_owned(),
                    name,
                    needs: None,
                })
                .collect(),
            // A seek's expression reads values, which [`Action::seek`] gives.
            Self::Clock { .. } | Self::Sound { .. } => Vec::new(),
        }
    }

    /// The expressions a `set` sets values to, each with the name it sets, in the order of the names; none for any
    /// other action.
    pub fn expressions(&self) -> Vec<(&Id, &Expression)> {
        match self {
            Self::Set(names) => names
                .iter()
                .filter_map(|(name, to)| match to {
                    SetTo::Expression(expression) => Some((name, expression)),
                    SetTo::Value(_) => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// A value of the board's state an action names ([`Action::uses`]), or that a `when` follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use<'a> {
    /// The action's name, or `when`, for what a failure says.
    pub action: &'static str,
    /// Where in the action it is named, as a problem's place goes on: `set.mode`, `toggle`, `step`, `values`, or
    /// `changes` for a `when`.
    pub at: String,
    /// The name, which the board's state must declare.
    pub name: &'a Id,
    /// The type it needs; any when `None`.
    pub needs: Option<StateType>,
}

impl Use<'_> {
    /// Whether a board whose state declares the name with a starting value of the type `declared`, or does not
    /// declare it when that is `None`, can have it: [`Code::NoSuchState`] for a name it does not declare, and
    /// [`Code::BadDocument`] for one of another type than it needs.
    pub fn check(&self, declared: Option<StateType>) -> Result<(), Failure> {
        let Self {
            action,
            name,
            needs,
            ..
        } = self;
        let what = if *action == "when" {
            "a `when` follows".to_owned()
        } else {
            format!("the `{action}` names")
        };
        match (declared, needs) {
            (None, _) => Err(Failure::new(
                Code::NoSuchState,
                format!("{what} `{name}`, which the board's state does not declare"),
                format!(
                    "declare `{name}` in the board's `state` with a starting value{}, or name a value it declares",
                    needs.map_or(String::new(), |needs| format!(", {}", needs.a_value()))
                ),
            )),
            (Some(declared), Some(needs)) if declared != *needs => Err(Failure::new(
                Code::BadDocument,
                format!(
                    "{what} `{name}`, which is {}, and {}",
                    declared.a_value(),
                    self.needs_what(*needs)
                ),
                format!(
                    "name a value of that type, or declare `{name}` with a starting value of it: a name keeps the \
                     type of its starting value"
                ),
            )),
            _ => Ok(()),
        }
    }

    /// What the action needs of the value, as a failure says it.
    fn needs_what(&self, needs: StateType) -> String {
        match self.action {
            "set" => format!("the value the `set` gives it is {}", needs.a_value()),
            "toggle" => "a `toggle` flips true or false".to_owned(),
            "step" => "a `step` adds to a number".to_owned(),
            action => format!("a `{action}` needs {}", needs.a_value()),
        }
    }
}

/// An action as it is written: each key it may give.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionWire {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_names"
    )]
    set: Option<BTreeMap<Id, SetTo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    toggle: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<Id>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    by: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    min: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wrap: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    send: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    values: Option<Vec<Id>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clock: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transport: Option<WireTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seek: Option<Expression>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sound: Option<Id>,
}

/// A `transport` as an action's wire form reads it: a clock's or a sound's, which the action's name tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WireTransport {
    Play,
    Pause,
    Stop,
    Toggle,
}

impl WireTransport {
    fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::Toggle => "toggle",
        }
    }

    fn of_clock(transport: Transport) -> Self {
        match transport {
            Transport::Play => Self::Play,
            Transport::Pause => Self::Pause,
            Transport::Toggle => Self::Toggle,
        }
    }

    fn of_sound(transport: SoundTransport) -> Self {
        match transport {
            SoundTransport::Play => Self::Play,
            SoundTransport::Stop => Self::Stop,
            SoundTransport::Toggle => Self::Toggle,
        }
    }
}

/// A `set`'s names, read as a document's `state` is: each an id, given once.
fn some_names<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<Id, SetTo>>, D::Error> {
    crate::state::names(deserializer).map(Some)
}

impl TryFrom<ActionWire> for Action {
    type Error = String;

    fn try_from(wire: ActionWire) -> Result<Self, Self::Error> {
        let named = [
            ("set", wire.set.is_some()),
            ("toggle", wire.toggle.is_some()),
            ("step", wire.step.is_some()),
            ("send", wire.send.is_some()),
            ("clock", wire.clock.is_some()),
            ("sound", wire.sound.is_some()),
        ];
        let given: Vec<&str> = named
            .iter()
            .filter(|(_, here)| *here)
            .map(|(name, _)| *name)
            .collect();
        let name = match given.as_slice() {
            [one] => *one,
            [] => {
                return Err(
                    "an action names one of `set`, `toggle`, `step`, `send`, `clock` and `sound`, and this one none"
                        .to_owned(),
                );
            }
            many => {
                return Err(format!(
                    "an action names one of `set`, `toggle`, `step`, `send`, `clock` and `sound`, and this one {}: write \
                     each as an action of its own",
                    many.iter()
                        .map(|name| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(" and ")
                ));
            }
        };
        let beside = [
            ("by", wire.by.is_some()),
            ("min", wire.min.is_some()),
            ("max", wire.max.is_some()),
            ("wrap", wire.wrap.is_some()),
            ("values", wire.values.is_some()),
            ("transport", wire.transport.is_some()),
            ("seek", wire.seek.is_some()),
        ];
        let own: &[&str] = match name {
            "step" => &["by", "min", "max", "wrap"],
            "send" => &["values"],
            "clock" => &["transport", "seek"],
            "sound" => &["transport"],
            _ => &[],
        };
        if let Some((stray, _)) = beside
            .iter()
            .find(|(key, here)| *here && !own.contains(key))
        {
            let takes = if own.is_empty() {
                "nothing beside it".to_owned()
            } else {
                own.iter()
                    .map(|key| format!("`{key}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(format!(
                "a `{name}` action has no `{stray}`; it takes {takes}"
            ));
        }
        Ok(match name {
            "set" => Self::Set(wire.set.unwrap_or_default()),
            "toggle" => Self::Toggle(wire.toggle.ok_or("a `toggle` names its value")?),
            "step" => Self::Step {
                value: wire.step.ok_or("a `step` names its value")?,
                by: wire.by,
                min: wire.min,
                max: wire.max,
                wrap: wire.wrap.unwrap_or(false),
            },
            "send" => Self::Send {
                what: wire.send.ok_or("a `send` names what it sends")?,
                values: wire.values.unwrap_or_default(),
            },
            "sound" => Self::Sound {
                item: wire.sound.ok_or("a `sound` action names its sound item")?,
                transport: match wire.transport {
                    Some(WireTransport::Play) => SoundTransport::Play,
                    Some(WireTransport::Stop) => SoundTransport::Stop,
                    Some(WireTransport::Toggle) => SoundTransport::Toggle,
                    Some(WireTransport::Pause) => {
                        return Err(
                            "a `sound` action's `transport` is `play`, `stop` or `toggle`, and this one `pause`: a \
                             sound stops and plays again from the start"
                                .to_owned(),
                        );
                    }
                    None => {
                        return Err(
                            "a `sound` action needs `transport`: `play`, `stop` or `toggle`"
                                .to_owned(),
                        );
                    }
                },
            },
            _ => Self::Clock {
                clock: wire.clock.ok_or("a `clock` action names its clock")?,
                seek: wire.seek,
                transport: match wire.transport {
                    None => None,
                    Some(WireTransport::Play) => Some(Transport::Play),
                    Some(WireTransport::Pause) => Some(Transport::Pause),
                    Some(WireTransport::Toggle) => Some(Transport::Toggle),
                    Some(other @ WireTransport::Stop) => {
                        return Err(format!(
                            "a `clock` action's `transport` is `play`, `pause` or `toggle`, and this one `{}`: a \
                             clock pauses where it stands",
                            other.name()
                        ));
                    }
                },
            },
        })
    }
}

impl From<Action> for ActionWire {
    fn from(action: Action) -> Self {
        let mut wire = Self {
            set: None,
            toggle: None,
            step: None,
            by: None,
            min: None,
            max: None,
            wrap: None,
            send: None,
            values: None,
            clock: None,
            transport: None,
            seek: None,
            sound: None,
        };
        match action {
            Action::Set(names) => wire.set = Some(names),
            Action::Toggle(name) => wire.toggle = Some(name),
            Action::Step {
                value,
                by,
                min,
                max,
                wrap,
            } => {
                wire.step = Some(value);
                wire.by = by;
                wire.min = min;
                wire.max = max;
                wire.wrap = wrap.then_some(true);
            }
            Action::Send { what, values } => {
                wire.send = Some(what);
                wire.values = (!values.is_empty()).then_some(values);
            }
            Action::Clock {
                clock,
                seek,
                transport,
            } => {
                wire.clock = Some(clock);
                wire.seek = seek;
                wire.transport = transport.map(WireTransport::of_clock);
            }
            Action::Sound { item, transport } => {
                wire.sound = Some(item);
                wire.transport = Some(WireTransport::of_sound(transport));
            }
        }
        wire
    }
}

/// A `when` of a document: the actions `do` runs as the value `changes` names changes, whoever changed it: the person,
/// the stand-in, an agent's `state_set`, or an action. A change the actions of a `when` make sets off no `when`.
///
/// ```json
/// {"changes": "mode", "do": [{"send": "mode", "values": ["mode"]}]}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// The value it follows, of any type, which the board's state must declare.
    pub changes: Id,
    /// The actions it runs, 1 to [`MAX_ACTIONS`].
    #[serde(rename = "do")]
    pub actions: Vec<Action>,
}

/// The keys a document binds, each with the actions it runs as the person presses it while the board is in front, the
/// canvas has the keyboard and no widget has it. On the wire an object, in its order: `{"<key>": [<action>, ...]}`.
/// A key is named as egui names it ([`KEY_NAMES`]), with `Ctrl+`, `Shift+` or `Ctrl+Shift+` before it: `ArrowRight`,
/// `N`, `Space`, `Ctrl+S`; a character, as `Questionmark`, without `Shift+`, and no key egui takes ([`read_key`]). It
/// is read with every name as written, one given twice twice, so that the check tells it at its place
/// ([`doing_problems`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys(pub Vec<(String, Vec<Action>)>);

impl Keys {
    /// Whether it binds no key.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The actions bound to the key written `key`, as [`key_binding`] writes a key pressed; none when it binds none.
    pub fn bound(&self, key: &str) -> Option<&[Action]> {
        self.0
            .iter()
            .find(|(bound, _)| bound == key)
            .map(|(_, actions)| actions.as_slice())
    }
}

impl Serialize for Keys {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, actions) in &self.0 {
            map.serialize_entry(key, actions)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeysVisitor;

        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = Keys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of keys, each with the list of actions it runs")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    keys.push((key, map.next_value::<Vec<Action>>()?));
                }
                Ok(Keys(keys))
            }
        }

        deserializer.deserialize_map(KeysVisitor)
    }
}

/// The keys a document may bind, as egui names them: the name of each of egui's keys, one name a key. A key bound is
/// one of these, with `Ctrl+`, `Shift+` or `Ctrl+Shift+` before it.
pub const KEY_NAMES: [&str; 117] = [
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "Escape",
    "Tab",
    "Backspace",
    "Enter",
    "Insert",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Copy",
    "Cut",
    "Paste",
    "Space",
    "Colon",
    "Comma",
    "Minus",
    "Period",
    "Plus",
    "Equals",
    "Semicolon",
    "OpenBracket",
    "CloseBracket",
    "OpenCurlyBracket",
    "CloseCurlyBracket",
    "Backtick",
    "Backslash",
    "Slash",
    "Pipe",
    "Questionmark",
    "Exclamationmark",
    "Quote",
    "Num0",
    "Num1",
    "Num2",
    "Num3",
    "Num4",
    "Num5",
    "Num6",
    "Num7",
    "Num8",
    "Num9",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "F13",
    "F14",
    "F15",
    "F16",
    "F17",
    "F18",
    "F19",
    "F20",
    "F21",
    "F22",
    "F23",
    "F24",
    "F25",
    "F26",
    "F27",
    "F28",
    "F29",
    "F30",
    "F31",
    "F32",
    "F33",
    "F34",
    "F35",
    "BrowserBack",
    "ShiftLeft",
    "ShiftRight",
    "ControlLeft",
    "ControlRight",
    "AltLeft",
    "AltRight",
    "SuperLeft",
    "SuperRight",
    "IntlBackslash",
];

/// The keys of [`KEY_NAMES`] that are characters: the digits and the punctuation. egui names the character a key
/// makes, with the modifiers as they are held, so Shift is part of the character: on a US layout "?" comes as
/// `Questionmark` with Shift held, and Shift with `Num1` as `Exclamationmark`, while another layout makes them without
/// it. A key pressed is matched with Shift left out for these ([`key_binding`]), and a document that binds one with
/// `Shift+` is refused ([`read_key`]). The letters and the keys that make no character keep Shift.
pub const CHARACTER_KEYS: [&str; 28] = [
    "Colon",
    "Comma",
    "Minus",
    "Period",
    "Plus",
    "Equals",
    "Semicolon",
    "OpenBracket",
    "CloseBracket",
    "OpenCurlyBracket",
    "CloseCurlyBracket",
    "Backtick",
    "Backslash",
    "Slash",
    "Pipe",
    "Questionmark",
    "Exclamationmark",
    "Quote",
    "Num0",
    "Num1",
    "Num2",
    "Num3",
    "Num4",
    "Num5",
    "Num6",
    "Num7",
    "Num8",
    "Num9",
];

/// The keys egui zooms the page with, Ctrl held, which a board therefore cannot bind with Ctrl ([`read_key`]); nor can
/// it bind Tab, with which egui moves the keyboard from one widget to the next.
pub const EGUI_ZOOM_KEYS: [&str; 4] = ["Plus", "Equals", "Minus", "Num0"];

/// The keys the canvas takes for itself (canvas #52), which a board therefore cannot bind, with or without Ctrl or
/// Shift ([`read_key`]): F5 turns the full view on and off, and F6 opens and closes the panel of notes. Escape is the
/// canvas's as well while the full view is on, which it leaves; a board's Escape runs in the normal view. A board
/// kept from before binds one still, and the binding never runs.
pub const CANVAS_KEYS: [&str; 2] = ["F5", "F6"];

/// The key that, with Ctrl, hands the agent what the clipboard holds (canvas #81): `Ctrl+V` is the canvas's own,
/// which a board cannot bind ([`read_key`]), and a binding of it kept from before never runs. `V` alone is a board's
/// to bind.
pub const CANVAS_PASTE_KEY: &str = "V";

/// The keys that, with Ctrl, put the words the person marked on the clipboard (canvas #101): `Ctrl+C` copies them,
/// and `Ctrl+X` cuts them out of a field. Both are the canvas's own, as `Ctrl+V` is ([`CANVAS_PASTE_KEY`]): a board
/// cannot bind one ([`read_key`]), and a binding of one kept from before never runs. `C` and `X` alone are a board's
/// to bind.
pub const CANVAS_COPY_KEYS: [&str; 2] = ["C", "X"];

/// The modifier keys among [`KEY_NAMES`] (canvas #97). The window passes none of them on as a key of its own: Shift,
/// Ctrl and Alt reach a board only as part of another key, so that a binding of one never runs, and an expression's
/// `held` cannot ask about one ([`read_held_key`]).
pub const MODIFIER_KEYS: [&str; 8] = [
    "ShiftLeft",
    "ShiftRight",
    "ControlLeft",
    "ControlRight",
    "AltLeft",
    "AltRight",
    "SuperLeft",
    "SuperRight",
];

/// The names of [`KEY_NAMES`] a board may bind a key by, as `describe` lists them in `key_names`: all but the
/// canvas's own ([`CANVAS_KEYS`]).
pub fn bindable_key_names() -> impl Iterator<Item = &'static str> {
    KEY_NAMES
        .iter()
        .copied()
        .filter(|name| !CANVAS_KEYS.contains(name))
}

/// Whether the key named `name` ([`KEY_NAMES`]) is a character, a digit or punctuation, for which Shift is part of
/// the character ([`CHARACTER_KEYS`]).
pub fn is_character_key(name: &str) -> bool {
    CHARACTER_KEYS.contains(&name)
}

/// A key as a document binds it, and as a key pressed is matched against the keys bound: `Ctrl+` when Ctrl is held,
/// `Shift+` when Shift is and the key is no character ([`CHARACTER_KEYS`]), in that order, then the key's name
/// ([`KEY_NAMES`]).
pub fn key_binding(ctrl: bool, shift: bool, name: &str) -> String {
    format!(
        "{}{}{name}",
        if ctrl { "Ctrl+" } else { "" },
        if shift && !is_character_key(name) {
            "Shift+"
        } else {
            ""
        }
    )
}

/// The key a document binds as `written`: whether it holds Ctrl, whether it holds Shift, and the key's name; or the
/// failure that says why egui names no such key, or why a board cannot bind it: `Shift+` before a character, which
/// is part of the character ([`CHARACTER_KEYS`]), a key egui takes for itself ([`EGUI_ZOOM_KEYS`]), and a key the
/// canvas takes for itself ([`CANVAS_KEYS`], and Ctrl with [`CANVAS_PASTE_KEY`] or one of [`CANVAS_COPY_KEYS`]).
pub fn read_key(written: &str) -> Result<(bool, bool, &'static str), Failure> {
    let (ctrl, rest) = match written.strip_prefix("Ctrl+") {
        Some(rest) => (true, rest),
        None => (false, written),
    };
    let (shift, name) = match rest.strip_prefix("Shift+") {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let hint = "name a key as egui does, such as ArrowRight, N, Space, Num1 or F2, with Ctrl+, Shift+ or Ctrl+Shift+ \
                before it; `canvas kinds key_names` lists every name";
    match KEY_NAMES.iter().find(|known| **known == name) {
        Some(known) if CANVAS_KEYS.contains(known) => Err(Failure::new(
            Code::BadDocument,
            format!(
                "the canvas takes {known}, which `{written}` binds, for itself: F5 turns the full view on and off, \
                 and F6 opens and closes the panel of notes"
            ),
            "bind another key; F5 and F6 stay the canvas's, with or without Ctrl or Shift",
        )),
        Some(known) if ctrl && *known == CANVAS_PASTE_KEY => Err(Failure::new(
            Code::BadDocument,
            format!(
                "the canvas takes `{written}` for itself: with it the person hands the agent what the clipboard \
                 holds"
            ),
            "bind another key; V alone is free",
        )),
        Some(known) if ctrl && CANVAS_COPY_KEYS.contains(known) => Err(Failure::new(
            Code::BadDocument,
            format!(
                "the canvas takes `{written}` for itself: with Ctrl+C the person copies the words they marked, and \
                 with Ctrl+X cuts them out of a field"
            ),
            format!("bind another key; {known} alone is free"),
        )),
        Some(&"Tab") => Err(Failure::new(
            Code::BadDocument,
            format!(
                "egui takes Tab, which `{written}` binds, to move the keyboard from one widget to the next"
            ),
            "bind another key; Tab and Shift+Tab stay egui's, for the person to reach the board's controls",
        )),
        Some(known) if shift && is_character_key(known) => Err(Failure::new(
            Code::BadDocument,
            format!(
                "`{written}` binds Shift with `{known}`, a character, and Shift is part of the character: one \
                 layout makes it with Shift and another without, and egui names the character made"
            ),
            format!(
                "bind the character itself, `{}`, which runs however the layout makes it",
                key_binding(ctrl, false, known)
            ),
        )),
        Some(known) if ctrl && !shift && EGUI_ZOOM_KEYS.contains(known) => Err(Failure::new(
            Code::BadDocument,
            format!("egui takes `{written}` to zoom the page"),
            "bind another key; Ctrl with Plus, Equals, Minus and Num0 stay egui's",
        )),
        Some(known) => Ok((ctrl, shift, known)),
        None if name.starts_with("Ctrl+") => Err(Failure::new(
            Code::BadDocument,
            format!("the key `{written}` gives Ctrl+ after Shift+"),
            "write Ctrl+ first: Ctrl+Shift+S",
        )),
        None => Err(Failure::new(
            Code::BadDocument,
            format!("egui names no key `{name}`, which `{written}` binds"),
            hint,
        )),
    }
}

/// The key an expression's `held` asks about as `written` (canvas #97), a key's name alone ([`KEY_NAMES`]); or the
/// failure that says why a board cannot ask about it: `Ctrl+` or `Shift+` before it, as a key counts as held
/// whether Shift is down or not, and never while Ctrl or Alt is, which make the canvas's and the desktop's own keys of
/// it; a key egui names none; the canvas's own keys ([`CANVAS_KEYS`]); Tab, with which egui moves the keyboard
/// from one widget to the next; and a modifier key ([`MODIFIER_KEYS`]), which is never down as a key of its own.
pub fn read_held_key(written: &str) -> Result<&'static str, Failure> {
    let hint = "name the key alone, as egui does, such as W, ArrowLeft or Space; `canvas kinds key_names` lists every \
                name";
    if written.starts_with("Ctrl+") || written.starts_with("Shift+") {
        return Err(Failure::new(
            Code::BadDocument,
            format!(
                "`held` asks about `{written}`, and it takes a key's name alone: a key counts as held with Shift \
                 down or not, and not with Ctrl down"
            ),
            hint,
        ));
    }
    match KEY_NAMES.iter().find(|known| **known == written) {
        Some(known) if CANVAS_KEYS.contains(known) => Err(Failure::new(
            Code::BadDocument,
            format!("`held` asks about {known}, which the canvas takes for itself"),
            "ask about another key; F5 and F6 stay the canvas's",
        )),
        Some(&"Tab") => Err(Failure::new(
            Code::BadDocument,
            "`held` asks about Tab, which egui takes to move the keyboard from one widget to the next",
            "ask about another key; Tab stays egui's, for the person to reach the board's controls",
        )),
        Some(known) if MODIFIER_KEYS.contains(known) => Err(Failure::new(
            Code::BadDocument,
            format!(
                "`held` asks about {known}, a modifier key, which reaches the canvas as no key of its own, and \
                 would never count as held"
            ),
            "ask about another key: a key counts as held with Shift down or not, and none does while Ctrl or Alt \
             is down",
        )),
        Some(known) => Ok(known),
        None => Err(Failure::new(
            Code::BadDocument,
            format!("egui names no key `{written}`, which `held` asks about"),
            hint,
        )),
    }
}

/// Whether a list of actions keeps its own rules: at most [`MAX_ACTIONS`] actions, each as [`Action::check`] checks it.
/// `what` names the list for the message, `do` or `keys.N`, and the failure names the action by its place in it.
pub fn check_actions(what: &str, actions: &[Action]) -> Result<(), Failure> {
    if actions.len() > MAX_ACTIONS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "`{what}` holds {} actions, past the {MAX_ACTIONS} one list holds",
                actions.len()
            ),
            "run fewer actions at once: a `set` sets several values in one action",
        ));
    }
    for (index, action) in actions.iter().enumerate() {
        action.check().map_err(|failure| Failure {
            message: format!("{what}[{index}]: {}", failure.message),
            ..failure
        })?;
    }
    Ok(())
}

/// Whether every value `actions` names is one the board declares, of the type each needs ([`Use::check`]), and every
/// expression a `set` sets a value to gives the type of its name ([`set_failure`]), where `declared` gives the type of
/// a name's starting value, `None` for a name the board does not declare; the first that is not is the failure, which
/// names its action by its place in the list `what`, and the name an expression sets.
pub fn check_uses(
    what: &str,
    actions: &[Action],
    declared: impl Fn(&Id) -> Option<StateType>,
) -> Result<(), Failure> {
    let types = |name: &Id| declared(name).map(Some);
    for (index, action) in actions.iter().enumerate() {
        let at = |failure: Failure| Failure {
            message: format!("{what}[{index}]: {}", failure.message),
            ..failure
        };
        for used in action.uses() {
            used.check(declared(used.name)).map_err(at)?;
        }
        for (name, expression) in action.expressions() {
            if let Some(type_of) = declared(name)
                && let Some(failure) = set_failure(name, type_of, expression, &types)
            {
                return Err(at(Failure {
                    message: format!("set.{name}: {}", failure.message),
                    ..failure
                }));
            }
        }
        if let Some(seek) = action.seek()
            && let Some(failure) = seek_failure(seek, &types)
        {
            return Err(at(Failure {
                message: format!("seek: {}", failure.message),
                ..failure
            }));
        }
    }
    Ok(())
}

/// Every problem of a document's `keys` and `when` with their own rules, whatever the board declares, each at its
/// place: at most [`MAX_KEYS`] keys, past which none is checked, at `keys`; each key one egui names ([`read_key`]), at
/// `keys`, and given once, at `keys.<key>`; at most [`MAX_WHENS`] whens, past which none is checked, at `when`; and
/// each list of actions not empty and as [`check_actions`] checks it, at `keys.<key>` and `when[<index>].do`. The
/// canvas and the command line check a document with it after the values its controls show and its pages turn on,
/// then with [`action_problems`], so that both tell the same problems in the same order.
pub fn doing_problems(keys: &Keys, when: &[When]) -> Vec<Problem> {
    let mut problems = Vec::new();
    if keys.0.len() > MAX_KEYS {
        problems.push(Problem::new(
            "keys",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the document binds {} keys, past the {MAX_KEYS} a board binds",
                    keys.0.len()
                ),
                format!("bind at most {MAX_KEYS} keys on one board"),
            ),
        ));
    } else {
        let mut seen = HashSet::new();
        for (key, actions) in &keys.0 {
            if let Err(failure) = read_key(key) {
                problems.push(Problem::new("keys", None, failure));
                continue;
            }
            let at = format!("keys.{key}");
            if !seen.insert(key.as_str()) {
                problems.push(Problem::new(
                    at,
                    None,
                    Failure::new(
                        Code::BadDocument,
                        format!("the key `{key}` is bound twice"),
                        "bind each key once, with every action it runs in its one list",
                    ),
                ));
                continue;
            }
            if let Err(failure) = not_empty(&at, actions).and_then(|()| check_actions(&at, actions))
            {
                problems.push(Problem::new(at, None, failure));
            }
        }
    }
    if when.len() > MAX_WHENS {
        problems.push(Problem::new(
            "when",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the document has {} whens, past the {MAX_WHENS} a board has",
                    when.len()
                ),
                "follow fewer values: one `when` runs every action its value's change needs",
            ),
        ));
    } else {
        for (index, follows) in when.iter().enumerate() {
            let at = format!("when[{index}].do");
            if let Err(failure) =
                not_empty(&at, &follows.actions).and_then(|()| check_actions(&at, &follows.actions))
            {
                problems.push(Problem::new(at, None, failure));
            }
        }
    }
    problems
}

/// Whether a key's or a `when`'s list of actions, at `at`, has one.
fn not_empty(at: &str, actions: &[Action]) -> Result<(), Failure> {
    if actions.is_empty() {
        return Err(Failure::new(
            Code::BadDocument,
            format!("`{at}` runs no action"),
            "give it one or more actions, such as [{\"step\": \"slide\"}], or leave it out",
        ));
    }
    Ok(())
}

/// The problems of one list of actions with the board's state, at `at`, such as `items[2].do` or
/// `clocks.song.cues[0].do`, as [`action_problems`] finds them in each list it reads: each value an action names, of
/// the type it needs, each expression a `set` sets, of its name's type, and each expression a `clock` action seeks
/// to, a number ([`seek_failure`]). A list past [`MAX_ACTIONS`] is a problem of its own, and is not read for its
/// names. `declared` is as for [`action_problems`].
pub fn list_problems(
    at: &str,
    item: Option<&Id>,
    actions: &[Action],
    declared: &dyn Fn(&Id) -> Option<Option<StateType>>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    if actions.len() > MAX_ACTIONS {
        return problems;
    }
    for (index, action) in actions.iter().enumerate() {
        for used in action.uses() {
            let declared = match declared(used.name) {
                None => None,
                Some(None) => continue,
                Some(Some(declared)) => Some(declared),
            };
            if let Err(failure) = used.check(declared) {
                problems.push(Problem::new(
                    format!("{at}[{index}].{}", used.at),
                    item,
                    failure,
                ));
            }
        }
        for (name, expression) in action.expressions() {
            if let Some(Some(type_of)) = declared(name)
                && expression.check().is_ok()
                && let Some(failure) = set_failure(name, type_of, expression, declared)
            {
                problems.push(Problem::new(
                    format!("{at}[{index}].set.{name}"),
                    item,
                    failure,
                ));
            }
        }
        if let Some(seek) = action.seek()
            && seek.check().is_ok()
            && let Some(failure) = seek_failure(seek, declared)
        {
            problems.push(Problem::new(format!("{at}[{index}].seek"), item, failure));
        }
    }
    problems
}

/// The problems of a document's actions and whens with its state: each value an action names must be one the
/// document's `state` declares, of the type the action needs ([`Use::check`]), and so must the value each `when`
/// follows, of any type; and each expression a `set` sets a declared name to must give the name's type, naming values
/// the state declares, of the types its operators take ([`set_failure`]), told at the name it sets, unless it breaks
/// its own rules, which is a problem of its own. `items` are the document's items that have no problem of their own,
/// each with its place among the document's items, its id, its `do` and its `links`, each link's actions checked as a
/// `do`'s, at `items[2].links.<name>`; `declared` gives the type of a name's starting value, `None` for
/// a name the state does not declare, and `Some(None)` for one it declares with a starting value that does not read,
/// which is a problem of its own already. Each problem is at its action's place and the name's place in it, such as
/// `items[2].do[0].step`, `keys.ArrowRight[1].set.mode` or `when[0].changes`. Keys and whens past their caps, and lists
/// past [`MAX_ACTIONS`], are problems of their own ([`doing_problems`]) and are not read for their names.
pub fn action_problems<'a, L: Into<crate::Lists<'a>>>(
    items: impl IntoIterator<Item = (usize, &'a Id, &'a [Action], L)>,
    keys: &Keys,
    when: &[When],
    declared: impl Fn(&Id) -> Option<Option<StateType>>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    let check = |problems: &mut Vec<Problem>, at: String, item: Option<&Id>, actions: &[Action]| {
        problems.extend(list_problems(&at, item, actions, &declared));
    };
    for (index, id, actions, lists) in items {
        check(
            &mut problems,
            format!("items[{index}].do"),
            Some(id),
            actions,
        );
        // Links past their cap are a problem of their own, and are not read for their names; a scene's nodes' lists
        // are read as its links' are (canvas #56).
        for (place, actions) in lists.into().each() {
            check(
                &mut problems,
                format!("items[{index}].{place}"),
                Some(id),
                actions,
            );
        }
    }
    if keys.0.len() <= MAX_KEYS {
        for (key, actions) in &keys.0 {
            check(&mut problems, format!("keys.{key}"), None, actions);
        }
    }
    if when.len() <= MAX_WHENS {
        for (index, follows) in when.iter().enumerate() {
            let changes = Use {
                action: "when",
                at: "changes".to_owned(),
                name: &follows.changes,
                needs: None,
            };
            match declared(&follows.changes) {
                Some(None) => {}
                given => {
                    if let Err(failure) = changes.check(given.flatten()) {
                        problems.push(Problem::new(
                            format!("when[{index}].changes"),
                            None,
                            failure,
                        ));
                    }
                }
            }
            check(
                &mut problems,
                format!("when[{index}].do"),
                None,
                &follows.actions,
            );
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::Links;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn read(wire: serde_json::Value) -> Result<Action, String> {
        serde_json::from_value::<Action>(wire.clone())
            .map_err(|error| error.to_string())
            .inspect(|action| {
                // From text as well as from a value, and back as it was written.
                let from_text: Action = serde_json::from_str(&wire.to_string()).unwrap();
                assert_eq!(&from_text, action);
            })
    }

    fn round_trip(wire: serde_json::Value) -> Action {
        let action = read(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        assert_eq!(serde_json::to_value(&action).unwrap(), wire);
        action
    }

    #[test]
    fn each_action_is_an_object_named_by_its_key_and_reads_back_as_it_was_written() {
        let set = round_trip(json!({"set": {"count": 0, "mode": "edit", "on": true, "gain": 0.5}}));
        let toggle = round_trip(json!({"toggle": "looping"}));
        let step = round_trip(json!({"step": "slide", "by": -1, "min": 0, "max": 2, "wrap": true}));
        round_trip(json!({"step": "slide"}));
        round_trip(json!({"step": "gain", "by": 0.25, "max": 1}));
        let send = round_trip(json!({"send": "note", "values": ["text", "mode"]}));
        round_trip(json!({"send": "done"}));
        let clock = round_trip(json!({"clock": "song", "transport": "play", "seek": 4}));
        round_trip(json!({"clock": "song", "transport": "toggle"}));
        round_trip(json!({"clock": "song", "seek": {"add": [{"clock": "song"}, 1]}}));
        let sound = round_trip(json!({"sound": "chime", "transport": "play"}));
        round_trip(json!({"sound": "chime", "transport": "stop"}));
        round_trip(json!({"sound": "chime", "transport": "toggle"}));
        assert_eq!(
            sound,
            Action::Sound {
                item: id("chime"),
                transport: SoundTransport::Play
            }
        );

        let names = [&set, &toggle, &step, &send, &clock, &sound].map(Action::name);
        assert_eq!(names, Action::NAMES);
        assert_eq!(
            step,
            Action::Step {
                value: id("slide"),
                by: Some(-1.0),
                min: Some(0.0),
                max: Some(2.0),
                wrap: true
            }
        );
        let Action::Set(names) = &set else {
            unreachable!()
        };
        assert_eq!(
            names[&id("mode")],
            SetTo::Value(StateValue::Text("edit".into()))
        );
        // `wrap: false` and an empty `values` say what leaving them out says, and are written so.
        assert_eq!(
            serde_json::to_value(read(json!({"step": "n", "wrap": false})).unwrap()).unwrap(),
            json!({"step": "n"})
        );
        assert_eq!(
            serde_json::to_value(read(json!({"send": "n", "values": []})).unwrap()).unwrap(),
            json!({"send": "n"})
        );
    }

    #[test]
    fn an_action_of_no_key_two_keys_or_a_key_of_another_action_does_not_read() {
        for (wrong, says) in [
            (json!({}), "and this one none"),
            (json!({"toggle": "a", "step": "b"}), "`toggle` and `step`"),
            (
                json!({"toggle": "a", "by": 2}),
                "a `toggle` action has no `by`; it takes nothing beside it",
            ),
            (
                json!({"send": "a", "wrap": true}),
                "a `send` action has no `wrap`; it takes `values`",
            ),
            (
                json!({"step": "a", "values": ["b"]}),
                "a `step` action has no `values`; it takes `by`, `min`",
            ),
            (json!({"flip": "a"}), "unknown field `flip`"),
            (json!({"set": {"a": null}}), "not null"),
            (json!({"set": {"a": [1]}}), "not an array"),
            (json!({"set": {"a b": 1}}), "not ' '"),
            (json!({"toggle": "a/b"}), "not '/'"),
            (json!(["toggle", "a"]), "invalid type"),
            (
                json!({"sound": "chime"}),
                "a `sound` action needs `transport`: `play`, `stop` or `toggle`",
            ),
            (
                json!({"sound": "chime", "transport": "pause"}),
                "a `sound` action's `transport` is `play`, `stop` or `toggle`, and this one `pause`",
            ),
            (
                json!({"clock": "song", "transport": "stop"}),
                "a `clock` action's `transport` is `play`, `pause` or `toggle`, and this one `stop`",
            ),
            (
                json!({"sound": "chime", "transport": "play", "seek": 0}),
                "a `sound` action has no `seek`; it takes `transport`",
            ),
            (
                json!({"sound": "chime", "clock": "song"}),
                "`clock` and `sound`",
            ),
            (
                json!({"sound": "chime", "transport": "rewind"}),
                "unknown variant `rewind`",
            ),
        ] {
            let error = serde_json::from_value::<Action>(wrong.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{wrong}: {error}");
        }
        // A name given twice in a `set` is in doubt, and is refused.
        let twice = serde_json::from_str::<Action>(r#"{"set": {"a": 1, "a": 2}}"#)
            .unwrap_err()
            .to_string();
        assert!(twice.contains("the name `a` is given twice"), "{twice}");
    }

    #[test]
    fn a_set_value_that_is_an_object_is_an_expression_that_keeps_its_own_rules() {
        let action =
            round_trip(json!({"set": {"total": {"add": [{"value": "a"}, 1]}, "mode": "edit"}}));
        assert_eq!(action.check(), Ok(()));
        assert_eq!(
            action.uses()[1].needs,
            None,
            "the expression gives the type"
        );
        let [(name, expression)] = action.expressions()[..] else {
            panic!("{action:?}")
        };
        assert_eq!(
            (name.as_str(), expression.names()),
            ("total", vec![&id("a")])
        );
        let broken = read(json!({"set": {"total": {"format": ["{}"]}}})).unwrap();
        let failure = broken.check().unwrap_err();
        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure
                .message
                .starts_with("set.total: the template of the format has 1"),
            "{}",
            failure.message
        );
        // An object of no operator does not read.
        assert!(read(json!({"set": {"total": {"plus": [1, 2]}}})).is_err());
    }

    #[test]
    fn an_expression_a_set_sets_a_value_to_names_declared_values_and_gives_the_names_type() {
        let go: Vec<Action> = serde_json::from_value(json!([
            {"set": {"count": {"add": [{"value": "count"}, 1]}}},
            {"set": {"count": {"format": ["{}", {"value": "count"}]}}},
            {"set": {"mode": {"choose": [{"value": "gone"}, "a", "b"]}}},
            {"set": {"lost": {"value": "count"}}},
            {"set": {"count": {"value": "odd"}}}
        ]))
        .unwrap();
        let state = crate::State::from([
            (id("mode"), StateValue::Text("edit".into())),
            (id("count"), StateValue::Number(0.0)),
        ]);
        let declared = |name: &Id| {
            if name.as_str() == "odd" {
                Some(None)
            } else {
                state.get(name).map(|value| Some(value.type_of()))
            }
        };
        let button = id("go");

        let problems = action_problems(
            [(1, &button, go.as_slice(), &Links::default())],
            &Keys::default(),
            &[],
            declared,
        );

        assert_eq!(
            told(&problems),
            [
                ("items[1].do[1].set.count", Some("go"), Code::BadDocument),
                ("items[1].do[2].set.mode", Some("go"), Code::NoSuchState),
                ("items[1].do[3].set.lost", Some("go"), Code::NoSuchState),
            ]
        );
        assert_eq!(
            problems[0].message,
            "the `set` names `count`, which is a number, and the expression it sets it to gives text"
        );
        assert!(
            problems[1].message.contains("names `gone` at `choose[0]`"),
            "{}",
            problems[1].message
        );
        let failure = check_uses("do", &go[..2], |name| {
            state.get(name).map(StateValue::type_of)
        })
        .unwrap_err();
        assert!(
            failure
                .message
                .starts_with("do[1]: set.count: the `set` names `count`"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn an_action_that_breaks_its_own_rules_is_refused_with_the_reason() {
        let long = "w".repeat(crate::MAX_STATE_TEXT_BYTES + 1);
        let many: Vec<String> = (0..=MAX_ACTION_NAMES).map(|n| format!("n{n}")).collect();
        let many_set: serde_json::Map<String, Value> =
            many.iter().map(|name| (name.clone(), json!(1))).collect();
        for (wrong, code, says) in [
            (json!({"set": {}}), Code::BadDocument, "names no value"),
            (json!({"set": many_set}), Code::TooLarge, "past the 32"),
            (
                json!({"set": {"note": long}}),
                Code::TooLarge,
                "the text of `note`",
            ),
            (
                json!({"step": "n", "by": 0}),
                Code::BadDocument,
                "this one's is 0",
            ),
            (
                json!({"step": "n", "min": 3, "max": 2}),
                Code::BadDocument,
                "from 3 to 2",
            ),
            (
                json!({"step": "n", "wrap": true, "max": 2}),
                Code::BadDocument,
                "needs both",
            ),
            (
                json!({"send": "s", "values": ["a", "b", "a"]}),
                Code::BadDocument,
                "names `a` twice",
            ),
            (
                json!({"send": "s", "values": many}),
                Code::TooLarge,
                "past the 32",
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
        assert!(
            read(json!({"step": "n", "min": 2, "max": 2, "wrap": true}))
                .unwrap()
                .check()
                .is_ok()
        );
        let list: Vec<Action> = (0..=MAX_ACTIONS)
            .map(|_| Action::Toggle(id("on")))
            .collect();
        let failure = check_actions("do", &list).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        let failure = check_actions(
            "do",
            &[Action::Toggle(id("on")), Action::Set(BTreeMap::new())],
        )
        .unwrap_err();
        assert!(
            failure.message.starts_with("do[1]: a `set` names no value"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn keys_and_whens_read_and_write_back_in_their_order() {
        // From text, as a JSON object's keys keep their order there.
        let keys: Keys = serde_json::from_str(
            r#"{"ArrowRight": [{"step": "slide"}], "Ctrl+Shift+S": [{"send": "save"}],
                "ArrowLeft": [{"step": "slide", "by": -1}]}"#,
        )
        .unwrap();
        let names: Vec<&str> = keys.0.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            names,
            ["ArrowRight", "Ctrl+Shift+S", "ArrowLeft"],
            "in the order written"
        );
        assert_eq!(
            serde_json::to_string(&keys).unwrap(),
            r#"{"ArrowRight":[{"step":"slide"}],"Ctrl+Shift+S":[{"send":"save"}],"ArrowLeft":[{"step":"slide","by":-1}]}"#
        );
        assert_eq!(
            keys.bound("Ctrl+Shift+S"),
            Some(
                &[Action::Send {
                    what: id("save"),
                    values: Vec::new()
                }][..]
            )
        );
        assert_eq!(keys.bound("S"), None);
        let when: When =
            serde_json::from_value(json!({"changes": "mode", "do": [{"toggle": "dirty"}]}))
                .unwrap();
        assert_eq!(
            serde_json::to_value(&when).unwrap(),
            json!({"changes": "mode", "do": [{"toggle": "dirty"}]})
        );
        assert!(serde_json::from_value::<When>(json!({"changes": "mode"})).is_err());
        assert!(
            serde_json::from_value::<When>(json!({"changes": "m", "do": [], "then": 1})).is_err()
        );
        assert!(serde_json::from_value::<Keys>(json!([["N", []]])).is_err());
        // A key given twice reads, each time, for the check to tell at its place.
        let twice: Keys =
            serde_json::from_str(r#"{"N": [{"toggle": "a"}], "N": [{"toggle": "b"}]}"#).unwrap();
        assert_eq!(twice.0.len(), 2);
    }

    #[test]
    fn a_key_is_named_as_egui_names_it_with_ctrl_and_shift_before_it() {
        assert_eq!(
            read_key("ArrowRight").unwrap(),
            (false, false, "ArrowRight")
        );
        assert_eq!(read_key("Ctrl+N").unwrap(), (true, false, "N"));
        assert_eq!(read_key("Shift+Space").unwrap(), (false, true, "Space"));
        assert_eq!(read_key("Ctrl+Shift+F7").unwrap(), (true, true, "F7"));
        for (wrong, says) in [
            ("Right", "egui names no key `Right`"),
            ("n", "egui names no key `n`"),
            ("Alt+N", "egui names no key `Alt+N`"),
            ("Shift+Ctrl+N", "gives Ctrl+ after Shift+"),
            ("", "egui names no key ``"),
        ] {
            let failure = read_key(wrong).unwrap_err();
            assert_eq!(failure.code, Code::BadDocument);
            assert!(
                failure.message.contains(says),
                "{wrong}: {}",
                failure.message
            );
        }
        assert_eq!(key_binding(true, true, "S"), "Ctrl+Shift+S");
        assert_eq!(key_binding(false, false, "Num1"), "Num1");
        // A character comes with Shift as the layout needs it to make it: Shift is part of the character, so "?"
        // with Shift held is the key `Questionmark`. A letter and a key that makes no character keep Shift.
        assert_eq!(key_binding(false, true, "Questionmark"), "Questionmark");
        assert_eq!(key_binding(true, true, "Plus"), "Ctrl+Plus");
        assert_eq!(key_binding(false, true, "N"), "Shift+N");
        assert_eq!(key_binding(false, true, "ArrowLeft"), "Shift+ArrowLeft");
        assert!(CHARACTER_KEYS.iter().all(|key| KEY_NAMES.contains(key)));
        assert!(EGUI_ZOOM_KEYS.iter().all(|key| KEY_NAMES.contains(key)));
        assert!(!is_character_key("Space") && !is_character_key("IntlBackslash"));
    }

    #[test]
    fn a_board_binds_a_character_without_shift_and_no_key_that_egui_takes() {
        assert_eq!(
            read_key("Questionmark").unwrap(),
            (false, false, "Questionmark")
        );
        assert_eq!(read_key("Ctrl+Num1").unwrap(), (true, false, "Num1"));
        assert_eq!(read_key("Shift+N").unwrap(), (false, true, "N"));
        assert_eq!(read_key("Shift+F4").unwrap(), (false, true, "F4"));
        assert_eq!(read_key("Ctrl+Plus").ok(), None);
        assert_eq!(read_key("Plus").unwrap(), (false, false, "Plus"));
        assert_eq!(read_key("Num0").unwrap(), (false, false, "Num0"));
        assert_eq!(read_key("V").unwrap(), (false, false, "V"));
        assert_eq!(read_key("C").unwrap(), (false, false, "C"));
        assert_eq!(read_key("X").unwrap(), (false, false, "X"));
        for (refused, says) in [
            (
                "Shift+Questionmark",
                "bind the character itself, `Questionmark`",
            ),
            ("Shift+Num1", "bind the character itself, `Num1`"),
            (
                "Ctrl+Shift+Comma",
                "bind the character itself, `Ctrl+Comma`",
            ),
            ("Tab", "egui takes Tab"),
            ("Shift+Tab", "egui takes Tab"),
            ("Ctrl+Tab", "egui takes Tab"),
            ("Ctrl+Plus", "to zoom the page"),
            ("Ctrl+Equals", "to zoom the page"),
            ("Ctrl+Minus", "to zoom the page"),
            ("Ctrl+Num0", "to zoom the page"),
            ("F5", "the canvas takes F5"),
            ("Ctrl+F5", "F5 and F6 stay the canvas's"),
            ("Shift+F6", "the canvas takes F6"),
            ("Ctrl+Shift+F6", "opens and closes the panel of notes"),
            ("Ctrl+V", "the canvas takes `Ctrl+V` for itself"),
            ("Ctrl+Shift+V", "V alone is free"),
            ("Ctrl+C", "the canvas takes `Ctrl+C` for itself"),
            ("Ctrl+Shift+C", "C alone is free"),
            ("Ctrl+X", "cuts them out of a field"),
            ("Ctrl+Shift+X", "X alone is free"),
        ] {
            let failure = read_key(refused).unwrap_err();
            assert_eq!(failure.code, Code::BadDocument, "{refused}");
            let said = format!("{} {}", failure.message, failure.hint);
            assert!(said.contains(says), "{refused}: {said}");
        }
        let keys: Keys = serde_json::from_value(json!({
            "Shift+Questionmark": [{"send": "help"}],
            "Tab": [{"send": "next"}],
            "Ctrl+Minus": [{"send": "smaller"}],
            "Shift+N": [{"send": "new"}],
            "N": [{"send": "next"}]
        }))
        .unwrap();
        assert_eq!(
            told(&doing_problems(&keys, &[])),
            [
                ("keys", None, Code::BadDocument),
                ("keys", None, Code::BadDocument),
                ("keys", None, Code::BadDocument),
            ],
            "`Shift+N` and `N` are two keys"
        );
        let unique: HashSet<&str> = KEY_NAMES.into_iter().collect();
        assert_eq!(unique.len(), KEY_NAMES.len(), "each name once");
        // The canvas's own keys are named, for the stand-in to press, and bound by no board.
        assert!(CANVAS_KEYS.iter().all(|key| KEY_NAMES.contains(key)));
        let bindable: Vec<&str> = bindable_key_names().collect();
        assert_eq!(bindable.len(), KEY_NAMES.len() - CANVAS_KEYS.len());
        assert!(!bindable.contains(&"F5") && !bindable.contains(&"F6"));
        assert!(
            bindable.contains(&"F4") && bindable.contains(&"F7") && bindable.contains(&"Escape")
        );
        let canvas: Keys = serde_json::from_value(json!({
            "F5": [{"send": "full"}],
            "Ctrl+F6": [{"send": "notes"}],
            "Escape": [{"send": "out"}]
        }))
        .unwrap();
        assert_eq!(
            told(&doing_problems(&canvas, &[])),
            [
                ("keys", None, Code::BadDocument),
                ("keys", None, Code::BadDocument),
            ],
            "a board binds Escape, and neither F5 nor F6"
        );
    }

    /// A problem as a test compares it: its place, its item, and its code.
    fn told(problems: &[Problem]) -> Vec<(&str, Option<&str>, Code)> {
        problems
            .iter()
            .map(|problem| {
                (
                    problem.at.as_str(),
                    problem.item.as_ref().map(Id::as_str),
                    problem.code,
                )
            })
            .collect()
    }

    #[test]
    fn a_documents_keys_and_whens_keep_their_own_rules_each_problem_at_its_place() {
        let keys: Keys = serde_json::from_str(
            r#"{
                "ArrowRight": [{"step": "slide"}],
                "Right": [{"step": "slide"}],
                "ArrowRight ": [],
                "N": [],
                "Ctrl+N": [{"step": "n", "by": 0}],
                "ArrowRight": [{"step": "slide", "by": -1}]
            }"#,
        )
        .unwrap();
        let when: Vec<When> = serde_json::from_value(json!([
            {"changes": "a", "do": [{"toggle": "b"}]},
            {"changes": "a", "do": []},
            {"changes": "a", "do": [{"set": {}}]}
        ]))
        .unwrap();

        let problems = doing_problems(&keys, &when);

        assert_eq!(
            told(&problems),
            [
                ("keys", None, Code::BadDocument),
                ("keys", None, Code::BadDocument),
                ("keys.N", None, Code::BadDocument),
                ("keys.Ctrl+N", None, Code::BadDocument),
                ("keys.ArrowRight", None, Code::BadDocument),
                ("when[1].do", None, Code::BadDocument),
                ("when[2].do", None, Code::BadDocument),
            ]
        );
        assert!(
            problems[2].message.contains("runs no action"),
            "{}",
            problems[2].message
        );
        assert!(
            problems[3].message.starts_with("keys.Ctrl+N[0]: "),
            "{}",
            problems[3].message
        );
        assert!(
            problems[4].message.contains("is bound twice"),
            "{}",
            problems[4].message
        );
        assert!(
            problems[6]
                .message
                .starts_with("when[2].do[0]: a `set` names no value"),
            "{}",
            problems[6].message
        );
        assert!(doing_problems(&Keys::default(), &[]).is_empty());
    }

    #[test]
    fn too_many_keys_or_whens_are_one_problem_each_and_none_of_them_is_checked() {
        let keys = Keys(
            (0..=MAX_KEYS)
                .map(|n| (format!("bad {n}"), Vec::new()))
                .collect(),
        );
        let when: Vec<When> = (0..=MAX_WHENS)
            .map(|_| When {
                changes: id("a"),
                actions: Vec::new(),
            })
            .collect();

        let problems = doing_problems(&keys, &when);
        let named = action_problems(
            std::iter::empty::<(usize, &Id, &[Action], &Links)>(),
            &keys,
            &when,
            |_| None,
        );

        assert_eq!(
            told(&problems),
            [
                ("keys", None, Code::TooLarge),
                ("when", None, Code::TooLarge)
            ]
        );
        assert!(named.is_empty(), "{named:?}");
    }

    #[test]
    fn every_value_an_action_or_a_when_names_is_one_the_state_declares_of_the_type_it_needs() {
        let go: Vec<Action> = serde_json::from_value(json!([
            {"set": {"mode": 1, "count": 0, "odd": 2}},
            {"toggle": "count"},
            {"step": "mode"},
            {"send": "go", "values": ["count", "gone", "mode"]}
        ]))
        .unwrap();
        let keys: Keys = serde_json::from_value(json!({"N": [{"toggle": "lost"}]})).unwrap();
        let when: Vec<When> = serde_json::from_value(json!([
            {"changes": "gone", "do": [{"step": "count"}]},
            {"changes": "odd", "do": [{"toggle": "on"}]}
        ]))
        .unwrap();
        let state = crate::State::from([
            (id("mode"), StateValue::Text("edit".into())),
            (id("count"), StateValue::Number(0.0)),
            (id("on"), StateValue::Bool(false)),
        ]);
        let declared = |name: &Id| {
            if name.as_str() == "odd" {
                Some(None)
            } else {
                state.get(name).map(|value| Some(value.type_of()))
            }
        };
        let button = id("go");

        // A link's actions are checked as the `do`'s are, at the link's place.
        let links: Links = serde_json::from_value(json!({
            "open": [{"toggle": "lost"}, {"send": "open", "values": ["mode"]}],
            "next": [{"set": {"count": 1}}]
        }))
        .unwrap();
        let problems = action_problems(
            [(3, &button, go.as_slice(), &links)],
            &keys,
            &when,
            declared,
        );

        assert_eq!(
            told(&problems),
            [
                ("items[3].do[0].set.mode", Some("go"), Code::BadDocument),
                ("items[3].do[1].toggle", Some("go"), Code::BadDocument),
                ("items[3].do[2].step", Some("go"), Code::BadDocument),
                ("items[3].do[3].values", Some("go"), Code::NoSuchState),
                (
                    "items[3].links.open[0].toggle",
                    Some("go"),
                    Code::NoSuchState
                ),
                ("keys.N[0].toggle", None, Code::NoSuchState),
                ("when[0].changes", None, Code::NoSuchState),
            ]
        );
        assert!(
            problems[0]
                .message
                .contains("which is text, and the value the `set` gives it is a number"),
            "{}",
            problems[0].message
        );
        assert!(
            problems[1]
                .message
                .contains("a `toggle` flips true or false"),
            "{}",
            problems[1].message
        );
        assert!(
            problems[4]
                .message
                .starts_with("the `toggle` names `lost`, which the board's state does not declare"),
            "{}",
            problems[4].message
        );
        assert!(
            problems[6].message.starts_with("a `when` follows `gone`"),
            "{}",
            problems[6].message
        );
        let failure =
            check_uses("do", &go, |name| state.get(name).map(StateValue::type_of)).unwrap_err();
        assert!(
            failure.message.starts_with("do[0]: the `set` names `mode`"),
            "{}",
            failure.message
        );
    }
}
