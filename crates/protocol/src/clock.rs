//! Clocks (canvas #49): a board's own time, which the canvas keeps by itself, with no agent attached.
//!
//! A board's document may declare clocks, at most [`MAX_CLOCKS`], each by a name, in `clocks` ([`Clocks`]). A clock's
//! position is in beats; its tempo is beats a minute, from [`MIN_TEMPO`] to [`MAX_TEMPO`], [`DEFAULT_TEMPO`] when not
//! given, so that a clock that counts seconds is one without a tempo; a tempo may follow the board's state, as an
//! expression ([`Expression`]), such as `{"value": "bpm"}`. A `loop`, `[from, to]`, at least one beat in
//! [`EVERY_PARTS`] long, sends a running clock at `to` or past it on from `from`, the overshoot kept. Its cues
//! ([`Cue`]), at most [`MAX_CUES`], run actions as the running clock passes a position: `at` one beat, once each
//! pass, or `every` so many beats from `from`.
//!
//! ```json
//! {"song": {"tempo": {"value": "bpm"}, "loop": [0, 16], "cues": [{"every": 1, "do": [{"send": "beat"}]}]}}
//! ```
//!
//! Whether a clock runs, and where it stands, is the board's state, never its document: `state_get` reads it
//! ([`ClockNow`]), a `clock` action plays, pauses, flips or seeks it ([`Action::Clock`]), and so does the request
//! `clock` and the person's `transport` control. Expressions read a clock's position with `{"clock": "<name>"}` and
//! whether it runs with `{"playing": "<name>"}`.
//!
//! A document is checked as a whole: each clock with its own rules and its tempo and its cues' actions against the
//! board's state ([`clock_problems`]), and every clock that an action, an expression or a control names, which the
//! document must declare ([`clock_use_problems`]).

use std::fmt;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use crate::action::{check_actions, list_problems};
use crate::control::{Control, write_some_number};
use crate::{
    Action, Code, Expression, Failure, Id, Keys, Lists, Live, MAX_CLOCKS, MAX_CUES, MAX_KEYS,
    MAX_LAYOUT_NODES, MAX_WHENS, Node, Problem, StateType, StateValue, When,
};

/// The farthest a position goes either side of 0, in beats: a seek, a cue's `at` and `from`, a loop's ends and a
/// transport control's `range` keep within it.
pub const MAX_BEATS: f64 = 1_000_000.0;

/// The slowest tempo, in beats a minute. A tempo that follows the board's state and gives less holds its clock.
pub const MIN_TEMPO: f64 = 1.0;

/// The fastest tempo, in beats a minute. A tempo that follows the board's state and gives more holds its clock.
pub const MAX_TEMPO: f64 = 1_000.0;

/// The tempo of a clock that gives none, in beats a minute: one beat a second, so that such a clock counts seconds.
pub const DEFAULT_TEMPO: f64 = 60.0;

/// The finest a cue's `every` may be: one beat in this many.
pub const EVERY_PARTS: f64 = 64.0;

/// What a clock's transport does: play it, pause it, or flip between the two. On the wire `play`, `pause` and
/// `toggle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    /// Run the clock from where it stands; a running clock runs on.
    Play,
    /// Stop the clock where it stands; a clock that stands stays.
    Pause,
    /// Play a clock that stands, and pause one that runs.
    Toggle,
}

impl Transport {
    /// Every transport, in its order.
    pub const ALL: [Self; 3] = [Self::Play, Self::Pause, Self::Toggle];

    /// Its name, as the wire writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Toggle => "toggle",
        }
    }

    /// The transport named `name`, if there is one.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|transport| transport.name() == name)
    }

    /// Whether a clock that runs or stands, as `playing` says, runs after it.
    pub fn plays(self, playing: bool) -> bool {
        match self {
            Self::Play => true,
            Self::Pause => false,
            Self::Toggle => !playing,
        }
    }
}

/// A clock as it stands now, as `state_get` answers it in `clocks` and the request `clock` answers it: whether it
/// runs, its position in beats, and its tempo.
///
/// ```json
/// {"playing": true, "position": 12.25, "tempo": 90}
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClockNow {
    /// Whether it runs.
    pub playing: bool,
    /// Where it stands, in beats.
    #[serde(serialize_with = "write_beats")]
    pub position: f64,
    /// Its tempo now, in beats a minute; none while a tempo that follows the board's state gives no value, or one
    /// outside [`MIN_TEMPO`] to [`MAX_TEMPO`], which holds the clock where it stands.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    pub tempo: Option<f64>,
}

/// Writes a position as a value of a board's state is written: a whole number as one, `4` and never `4.0`.
fn write_beats<S: Serializer>(beats: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    StateValue::Number(*beats).serialize(serializer)
}

/// Writes two numbers as [`write_beats`] writes one.
fn write_pair<S: Serializer>(pair: &Option<[f64; 2]>, serializer: S) -> Result<S::Ok, S::Error> {
    match pair {
        Some([from, to]) => {
            [StateValue::Number(*from), StateValue::Number(*to)].serialize(serializer)
        }
        None => serializer.serialize_none(),
    }
}

/// One clock of a board's document: its tempo, its loop and its cues.
///
/// ```json
/// {"tempo": 90, "loop": [0, 16], "cues": [{"at": 0, "do": [{"send": "bar"}]}]}
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    /// Its tempo, in beats a minute: a number from [`MIN_TEMPO`] to [`MAX_TEMPO`], or an expression of the board's
    /// state that gives one, which a change of the state follows, the beat kept where it is; [`DEFAULT_TEMPO`] when
    /// not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<Expression>,
    /// `[from, to]`, `from` at least one beat in [`EVERY_PARTS`] below `to`: a running clock at `to` or past it goes
    /// on from `from`, the overshoot kept, wherever it was played or sought from; one before `from` runs into the
    /// loop. None when not given: the clock runs on.
    #[serde(
        default,
        rename = "loop",
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_pair"
    )]
    pub looped: Option<[f64; 2]>,
    /// Its cues, in their order, at most [`MAX_CUES`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<Cue>,
}

impl Clock {
    /// Its tempo with the board's values as `value` gives them, in beats a minute: its number, what its expression
    /// gives, or [`DEFAULT_TEMPO`] without one; none when the expression gives no value, or one outside
    /// [`MIN_TEMPO`] to [`MAX_TEMPO`], which holds the clock where it stands.
    pub fn tempo_with<'v>(&self, value: &dyn Fn(&Id) -> Option<&'v StateValue>) -> Option<f64> {
        let Some(tempo) = &self.tempo else {
            return Some(DEFAULT_TEMPO);
        };
        match tempo.evaluate(value)?.as_ref() {
            StateValue::Number(tempo) if (MIN_TEMPO..=MAX_TEMPO).contains(tempo) => Some(*tempo),
            _ => None,
        }
    }

    /// Its loop, `(from, to)`, when it keeps its rules: two finite numbers, `from` at least one beat in
    /// [`EVERY_PARTS`] below `to`.
    pub fn loop_range(&self) -> Option<(f64, f64)> {
        let [from, to] = self.looped?;
        (from.is_finite() && to.is_finite() && long_enough(from, to)).then_some((from, to))
    }

    /// Whether it keeps its own rules, whatever the board declares, or the first problem, with its place in the clock,
    /// such as `tempo`, `loop` or `cues[3].every`.
    fn own_problems(&self) -> Vec<(String, Failure)> {
        let mut problems = Vec::new();
        if let Some(tempo) = &self.tempo {
            let failure = match tempo {
                Expression::Literal(StateValue::Number(tempo)) => {
                    (!(MIN_TEMPO..=MAX_TEMPO).contains(tempo)).then(|| {
                        Failure::new(
                            Code::BadDocument,
                            format!(
                                "a clock's `tempo` is {MIN_TEMPO} to {MAX_TEMPO} beats a minute, and this one's is \
                                 {tempo}"
                            ),
                            "give a tempo such as 90, or leave it out for 60 beats a minute, a beat a second",
                        )
                    })
                }
                Expression::Literal(other) => Some(Failure::new(
                    Code::BadDocument,
                    format!(
                        "a clock's `tempo` is a number of beats a minute, or an expression that gives one, and this \
                         one is {}",
                        other.type_of().a_value()
                    ),
                    "give a tempo such as 90, or one that follows a value, such as {\"value\": \"bpm\"}",
                )),
                expression => expression.check().err().or_else(|| {
                    let reads = if !expression.clocks().is_empty() {
                        Some("a clock")
                    } else if !expression.sounds().is_empty() {
                        Some("a sound")
                    } else if !expression.held_keys().is_empty() {
                        Some("a key")
                    } else {
                        None
                    };
                    reads.map(|reads| {
                        Failure::new(
                            Code::BadDocument,
                            format!(
                                "a clock's `tempo` reads {reads}, and a tempo follows the board's state alone"
                            ),
                            "let the tempo follow a value of the board's state, such as {\"value\": \"bpm\"}",
                        )
                    })
                }),
            };
            problems.extend(failure.map(|failure| ("tempo".to_owned(), failure)));
        }
        if let Some([from, to]) = self.looped {
            let failure = check_beats("loop", from)
                .and_then(|()| check_beats("loop", to))
                .and_then(|()| {
                    if long_enough(from, to) {
                        Ok(())
                    } else {
                        Err(Failure::new(
                            Code::BadDocument,
                            format!(
                                "a clock's `loop` goes from a position at least 1/{EVERY_PARTS} of a beat below the \
                                 one it goes to, and this one goes from {from} to {to}"
                            ),
                            "give the loop as [from, to] in beats, such as [0, 16]",
                        ))
                    }
                });
            if let Err(failure) = failure {
                problems.push(("loop".to_owned(), failure));
            }
        }
        if self.cues.len() > MAX_CUES {
            problems.push((
                "cues".to_owned(),
                Failure::new(
                    Code::TooLarge,
                    format!(
                        "the clock has {} cues, past the {MAX_CUES} a clock has",
                        self.cues.len()
                    ),
                    "cue fewer positions: a cue with `every` runs at every so many beats",
                ),
            ));
            return problems;
        }
        for (index, cue) in self.cues.iter().enumerate() {
            if let Some((at, failure)) = cue.own_problem() {
                problems.push((format!("cues[{index}].{at}"), failure));
            }
        }
        problems
    }
}

/// Whether a loop from `from` to `to` is at least one beat in [`EVERY_PARTS`] long, the least a cue's `every` is.
fn long_enough(from: f64, to: f64) -> bool {
    (to - from) * EVERY_PARTS >= 1.0
}

/// A position in beats, as a cue, a seek, a loop or a transport control gives one: finite, and within [`MAX_BEATS`]
/// either side of 0. `what` names it for the message.
pub fn check_beats(what: &str, beats: f64) -> Result<(), Failure> {
    if beats.is_finite() && beats.abs() <= MAX_BEATS {
        return Ok(());
    }
    Err(Failure::new(
        Code::BadDocument,
        format!(
            "`{what}` is a position in beats, finite and within {MAX_BEATS} either side of 0, and this one is {beats}"
        ),
        "give a position such as 0, 4 or 15.5",
    ))
}

/// When a cue runs: at one position, or at every so many beats from a position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CueAt {
    /// As the running clock passes this position, in beats: once each pass, and again each time a loop brings it
    /// round.
    At(f64),
    /// As the running clock passes each position `from + k * every`, for each whole `k` from 0 up.
    Every {
        /// How many beats apart, at least one beat in [`EVERY_PARTS`].
        every: f64,
        /// The first position; 0 when not given.
        from: Option<f64>,
    },
}

/// A cue of a clock: the actions `do` runs as the running clock passes its position, once each pass, `at` one beat
/// or `every` so many beats from `from`. A seek or a play passes nothing. The events its actions send say `by`
/// `clock`, with the clock and the beat of the cue.
///
/// ```json
/// {"at": 4, "do": [{"set": {"chord": "F"}}]}
/// {"every": 1, "from": 0, "do": [{"send": "beat"}]}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "CueWire", into = "CueWire")]
pub struct Cue {
    /// Where it runs.
    pub when: CueAt,
    /// The actions it runs, 1 to [`MAX_ACTIONS`](crate::MAX_ACTIONS).
    pub actions: Vec<Action>,
}

impl Cue {
    /// The first problem it has with its own rules, with its place in the cue: `at`, `every` or `from` a position
    /// as [`check_beats`] checks it, `every` at least one beat in [`EVERY_PARTS`], and `do` not empty, checked as
    /// [`check_actions`] checks a list.
    fn own_problem(&self) -> Option<(&'static str, Failure)> {
        match self.when {
            CueAt::At(at) => {
                if let Err(failure) = check_beats("at", at) {
                    return Some(("at", failure));
                }
            }
            CueAt::Every { every, from } => {
                if !(every.is_finite() && every * EVERY_PARTS >= 1.0 && every <= MAX_BEATS) {
                    return Some((
                        "every",
                        Failure::new(
                            Code::BadDocument,
                            format!(
                                "a cue's `every` is at least one beat in {EVERY_PARTS} and at most {MAX_BEATS} \
                                 beats, and this one's is {every}"
                            ),
                            "give `every` a number of beats such as 1, 4 or 0.25",
                        ),
                    ));
                }
                if let Some(from) = from
                    && let Err(failure) = check_beats("from", from)
                {
                    return Some(("from", failure));
                }
            }
        }
        if self.actions.is_empty() {
            return Some((
                "do",
                Failure::new(
                    Code::BadDocument,
                    "the cue runs no action",
                    "give it one or more actions, such as [{\"send\": \"beat\"}], or leave the cue out",
                ),
            ));
        }
        check_actions("do", &self.actions)
            .err()
            .map(|failure| ("do", failure))
    }

    /// The beat of its `n`th position, from 0: its `at` for the first, and `from + n * every` for every one of an
    /// `every`.
    pub fn nth(&self, n: u64) -> Option<f64> {
        match self.when {
            CueAt::At(at) => (n == 0).then_some(at),
            #[allow(clippy::cast_precision_loss)]
            CueAt::Every { every, from } => Some(from.unwrap_or(0.0) + n as f64 * every),
        }
    }
}

/// A cue as it is written: `at`, or `every` with `from`, and `do`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CueWire {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    at: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    every: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    from: Option<f64>,
    #[serde(rename = "do")]
    actions: Vec<Action>,
}

impl TryFrom<CueWire> for Cue {
    type Error = String;

    fn try_from(wire: CueWire) -> Result<Self, Self::Error> {
        let when = match (wire.at, wire.every, wire.from) {
            (Some(at), None, None) => CueAt::At(at),
            (None, Some(every), from) => CueAt::Every { every, from },
            (Some(_), None, Some(_)) => {
                return Err("a cue's `from` goes with `every`, and this cue gives `at`".to_owned());
            }
            (Some(_), Some(_), _) => {
                return Err(
                    "a cue runs `at` one position or `every` so many beats, and this one gives both".to_owned(),
                );
            }
            (None, None, _) => {
                return Err(
                    "a cue runs `at` one position or `every` so many beats, and this one gives neither".to_owned(),
                );
            }
        };
        Ok(Self {
            when,
            actions: wire.actions,
        })
    }
}

impl From<Cue> for CueWire {
    fn from(cue: Cue) -> Self {
        let (at, every, from) = match cue.when {
            CueAt::At(at) => (Some(at), None, None),
            CueAt::Every { every, from } => (None, Some(every), from),
        };
        Self {
            at,
            every,
            from,
            actions: cue.actions,
        }
    }
}

/// The clocks a document declares, each by its name, in the order written. On the wire an object:
/// `{"<name>": <clock>, ...}`. It is read with every name as written, one given twice twice, so that the check tells it
/// at its place ([`clock_problems`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clocks(pub Vec<(Id, Clock)>);

impl Clocks {
    /// Whether it declares no clock.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The clock of the name `name`, the first when it is given twice.
    pub fn get(&self, name: &Id) -> Option<&Clock> {
        self.0
            .iter()
            .find(|(named, _)| named == name)
            .map(|(_, clock)| clock)
    }

    /// Whether it declares a clock of the name `name`.
    pub fn has(&self, name: &Id) -> bool {
        self.get(name).is_some()
    }
}

impl Serialize for Clocks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, clock) in &self.0 {
            map.serialize_entry(name, clock)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Clocks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ClocksVisitor;

        impl<'de> Visitor<'de> for ClocksVisitor {
            type Value = Clocks;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of clocks, each by its name")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Clocks, A::Error> {
                let mut clocks = Vec::new();
                while let Some(name) = map.next_key::<Id>()? {
                    clocks.push((name, map.next_value::<Clock>()?));
                }
                Ok(Clocks(clocks))
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Clocks, E> {
                Ok(Clocks::default())
            }
        }

        deserializer.deserialize_any(ClocksVisitor)
    }
}

/// Every problem of a document's clocks, each at its place, such as `clocks.song.tempo` or `clocks.song.cues[3].every`:
/// at most [`MAX_CLOCKS`], past which none is checked, at `clocks`; each name given once, at `clocks.<name>`; each
/// clock with its own rules; its tempo's expression naming values the board's state declares, of the types its
/// operators take, and giving a number; and its cues' actions, as [`list_problems`] finds them, at
/// `clocks.<name>.cues[<index>].do`. `declared` is as for [`action_problems`](crate::action_problems). The canvas and
/// the command line check a document with it after its actions, and with [`clock_use_problems`] after it.
pub fn clock_problems(
    clocks: &Clocks,
    declared: impl Fn(&Id) -> Option<Option<StateType>>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    if clocks.0.len() > MAX_CLOCKS {
        problems.push(Problem::new(
            "clocks",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the document declares {} clocks, past the {MAX_CLOCKS} a board has",
                    clocks.0.len()
                ),
                "run fewer clocks on one board: cues of one clock run at as many positions as it needs",
            ),
        ));
        return problems;
    }
    let mut seen = std::collections::HashSet::new();
    for (name, clock) in &clocks.0 {
        let at = format!("clocks.{name}");
        if !seen.insert(name) {
            problems.push(Problem::new(
                at,
                None,
                Failure::new(
                    Code::BadDocument,
                    format!("the clock `{name}` is declared twice"),
                    "declare each clock once, with every cue it runs",
                ),
            ));
            continue;
        }
        let own = clock.own_problems();
        let tempo_own = own.iter().any(|(place, _)| place == "tempo");
        for (place, failure) in own {
            problems.push(Problem::new(format!("{at}.{place}"), None, failure));
        }
        if let Some(tempo) = &clock.tempo
            && !tempo_own
            && !matches!(tempo, Expression::Literal(_))
            && let Some(failure) = tempo_failure(tempo, &declared)
        {
            problems.push(Problem::new(format!("{at}.tempo"), None, failure));
        }
        if clock.cues.len() <= MAX_CUES {
            for (index, cue) in clock.cues.iter().enumerate() {
                problems.extend(list_problems(
                    &format!("{at}.cues[{index}].do"),
                    None,
                    &cue.actions,
                    &declared,
                ));
            }
        }
    }
    problems
}

/// The failure of a clock's tempo, an expression that must give a number, with the board's state as `types` gives
/// it; none when it fits.
pub fn tempo_failure(
    tempo: &Expression,
    types: &dyn Fn(&Id) -> Option<Option<StateType>>,
) -> Option<Failure> {
    match tempo.type_in(types) {
        Err(failure) => Some(failure),
        Ok(Some(gives)) if gives != StateType::Number => Some(Failure::new(
            Code::BadDocument,
            format!(
                "a clock's `tempo` is a number of beats a minute, and its expression gives {}",
                gives.a_value()
            ),
            "let the tempo follow a number of the board's state, such as {\"value\": \"bpm\"}",
        )),
        Ok(_) => None,
    }
}

/// The failure for a clock that something names and the board's document does not declare: `what` says what names
/// it.
pub fn no_such_clock(what: &str, name: &Id) -> Failure {
    Failure::new(
        Code::NoSuchClock,
        format!("{what} names the clock `{name}`, which the board's document does not declare"),
        format!(
            "declare `{name}` in the document's `clocks`, such as {{\"{name}\": {{\"tempo\": 90}}}}, or name a clock it \
             declares"
        ),
    )
}

/// The clocks a list of actions names, each with its place in the list: a `clock` action's at `[0].clock`, and those
/// the expressions of a `set` or a seek read at `[0].set.<name>` and `[0].seek`.
pub fn actions_clocks(actions: &[Action]) -> Vec<(String, &Id)> {
    let mut found = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        if let Some(clock) = action.clock() {
            found.push((format!("[{index}].clock"), clock));
        }
        for (name, expression) in action.expressions() {
            found.extend(
                expression
                    .clocks()
                    .into_iter()
                    .map(|clock| (format!("[{index}].set.{name}"), clock)),
            );
        }
        if let Some(seek) = action.seek() {
            found.extend(
                seek.clocks()
                    .into_iter()
                    .map(|clock| (format!("[{index}].seek"), clock)),
            );
        }
    }
    found
}

/// The clocks an item names, each with its place in the item: those of its `do` and its links' actions
/// ([`actions_clocks`]), those its live properties read, at `live.<property>`, and a transport control's, at
/// `content.clock`.
pub fn item_clocks<'a>(
    actions: &'a [Action],
    lists: impl Into<Lists<'a>>,
    live: &'a Live,
    control: Option<&'a Control>,
) -> Vec<(String, &'a Id)> {
    let lists = lists.into();
    let mut found: Vec<(String, &Id)> = actions_clocks(actions)
        .into_iter()
        .map(|(at, clock)| (format!("do{at}"), clock))
        .collect();
    for (place, actions) in lists.each() {
        found.extend(
            actions_clocks(actions)
                .into_iter()
                .map(|(at, clock)| (format!("{place}{at}"), clock)),
        );
    }
    found.extend(lists.clocks());
    for (property, expression) in live.given() {
        found.extend(
            expression
                .clocks()
                .into_iter()
                .map(|clock| (format!("live.{property}"), clock)),
        );
    }
    if let Some(Control::Transport(transport)) = control {
        found.push(("content.clock".to_owned(), &transport.clock));
    }
    found
}

/// The first clock an item names that the board's clocks, as `has` tells them, do not have, with its place in the
/// item ([`item_clocks`]).
pub fn item_clock_failure<'a>(
    actions: &'a [Action],
    lists: impl Into<Lists<'a>>,
    live: &'a Live,
    control: Option<&'a Control>,
    has: impl Fn(&Id) -> bool,
) -> Option<(String, Failure)> {
    item_clocks(actions, lists, live, control)
        .into_iter()
        .find(|(_, clock)| !has(clock))
        .map(|(at, clock)| (at, no_such_clock("the item", clock)))
}

/// The problems of a document's clocks with what names them, each at its place: each clock an item names, by a
/// `clock` action, an expression or a transport control, at `items[<index>].<place>` ([`item_clocks`]); each clock a
/// layout node's `shown` reads, at `layout`; and each clock a key's, a `when`'s or a cue's actions name, at
/// `keys.<key>[0].clock`, `when[0].do[0].clock` or `clocks.<name>.cues[0].do[0].clock`, must be one `clocks` declares,
/// [`Code::NoSuchClock`] otherwise. `items` are the document's items that have no problem of their own, each with its
/// place among the document's items, its id, its `do`, its `links`, its `live` and its control when it is one. Lists
/// past their caps are problems of their own, and are not read. The canvas and the command line check a document with
/// it after [`clock_problems`].
pub fn clock_use_problems<'a, L: Into<Lists<'a>>>(
    items: impl IntoIterator<
        Item = (
            usize,
            &'a Id,
            &'a [Action],
            L,
            &'a Live,
            Option<&'a Control>,
        ),
    >,
    layout: Option<&Node>,
    keys: &Keys,
    when: &[When],
    clocks: &Clocks,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (index, id, actions, links, live, control) in items {
        for (at, clock) in item_clocks(actions, links, live, control) {
            if !clocks.has(clock) {
                problems.push(Problem::new(
                    format!("items[{index}].{at}"),
                    Some(id),
                    no_such_clock("the item", clock),
                ));
            }
        }
    }
    if let Some(layout) = layout
        && layout.nodes() <= MAX_LAYOUT_NODES
    {
        for (place, clock) in layout.shown_clocks() {
            if !clocks.has(clock) {
                problems.push(Problem::new(
                    "layout",
                    None,
                    no_such_clock(&format!("the node at {place}: live.shown"), clock),
                ));
            }
        }
    }
    let mut list = |at: String, actions: &[Action]| {
        if actions.len() > crate::MAX_ACTIONS {
            return;
        }
        for (place, clock) in actions_clocks(actions) {
            if !clocks.has(clock) {
                problems.push(Problem::new(
                    format!("{at}{place}"),
                    None,
                    no_such_clock("the action", clock),
                ));
            }
        }
    };
    if keys.0.len() <= MAX_KEYS {
        for (key, actions) in &keys.0 {
            list(format!("keys.{key}"), actions);
        }
    }
    if when.len() <= MAX_WHENS {
        for (index, follows) in when.iter().enumerate() {
            list(format!("when[{index}].do"), &follows.actions);
        }
    }
    if clocks.0.len() <= MAX_CLOCKS {
        for (name, clock) in &clocks.0 {
            if clock.cues.len() > MAX_CUES {
                continue;
            }
            for (index, cue) in clock.cues.iter().enumerate() {
                list(format!("clocks.{name}.cues[{index}].do"), &cue.actions);
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Links;
    use crate::State;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn clocks(wire: serde_json::Value) -> Clocks {
        let read: Clocks =
            serde_json::from_value(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            wire,
            "reads back as written"
        );
        read
    }

    /// The problems of `clocks` with a state that declares `state`, as place and code.
    fn problems(clocks: &Clocks, state: serde_json::Value) -> Vec<(String, Code)> {
        let state: State = serde_json::from_value(state).unwrap();
        clock_problems(clocks, |name| {
            state.get(name).map(|value| Some(value.type_of()))
        })
        .into_iter()
        .map(|problem| (problem.at, problem.code))
        .collect()
    }

    fn at(place: &str, code: Code) -> (String, Code) {
        (place.to_owned(), code)
    }

    #[test]
    fn clocks_and_their_cues_read_back_as_they_were_written() {
        let read = clocks(json!({
            "song": {
                "tempo": {"value": "bpm"},
                "loop": [0, 16],
                "cues": [
                    {"at": 4, "do": [{"set": {"chord": "F"}}]},
                    {"every": 1, "from": 0.5, "do": [{"send": "beat", "values": ["chord"]}]},
                    {"every": 0.25, "do": [{"clock": "song", "transport": "pause"}]}
                ]
            },
            "seconds": {},
            "fixed": {"tempo": 90.5}
        }));
        assert_eq!(read.0.len(), 3);
        let song = read.get(&id("song")).unwrap();
        assert_eq!(song.loop_range(), Some((0.0, 16.0)));
        assert_eq!(song.cues[0].when, CueAt::At(4.0));
        assert_eq!(
            song.cues[1].when,
            CueAt::Every {
                every: 1.0,
                from: Some(0.5)
            }
        );
        assert_eq!(song.cues[1].nth(2), Some(2.5));
        assert_eq!(song.cues[0].nth(1), None);
        assert!(problems(&read, json!({"bpm": 90, "chord": "Am"})).is_empty());
        let none: Clocks = serde_json::from_value(json!(null)).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn a_cue_is_at_one_position_or_every_so_many_beats_and_not_both() {
        let read = |wire: serde_json::Value| {
            serde_json::from_value::<Cue>(wire).map_err(|error| error.to_string())
        };
        assert!(
            read(json!({"at": 1, "every": 1, "do": []}))
                .unwrap_err()
                .contains("both")
        );
        assert!(read(json!({"do": []})).unwrap_err().contains("neither"));
        assert!(
            read(json!({"at": 1, "from": 0, "do": []}))
                .unwrap_err()
                .contains("`from`")
        );
        assert!(read(json!({"at": 1, "then": 0, "do": []})).is_err());
    }

    #[test]
    fn a_tempo_is_a_number_in_range_or_follows_a_number_and_holds_its_clock_out_of_range() {
        let values: State =
            serde_json::from_value(json!({"bpm": 90, "slow": 0, "name": "x"})).unwrap();
        let value = |name: &Id| values.get(name);
        let tempo = |wire: serde_json::Value| -> Option<f64> {
            serde_json::from_value::<Clock>(json!({"tempo": wire}))
                .unwrap()
                .tempo_with(&value)
        };
        assert_eq!(Clock::default().tempo_with(&value), Some(DEFAULT_TEMPO));
        assert_eq!(tempo(json!(120)), Some(120.0));
        assert_eq!(tempo(json!({"value": "bpm"})), Some(90.0));
        assert_eq!(
            tempo(json!({"value": "slow"})),
            None,
            "a tempo out of range holds the clock"
        );
        assert_eq!(
            tempo(json!({"value": "gone"})),
            None,
            "a tempo with no value holds the clock"
        );

        assert_eq!(
            problems(
                &clocks(json!({"a": {"tempo": 0}, "b": {"tempo": 1001}, "c": {"tempo": 1000}})),
                json!({})
            ),
            [
                at("clocks.a.tempo", Code::BadDocument),
                at("clocks.b.tempo", Code::BadDocument)
            ]
        );
        assert_eq!(
            problems(
                &clocks(json!({
                    "a": {"tempo": "fast"},
                    "b": {"tempo": {"value": "name"}},
                    "c": {"tempo": {"value": "gone"}},
                    "d": {"tempo": {"clock": "a"}},
                    "e": {"tempo": {"choose": [{"held": "Space"}, 120, 60]}}
                })),
                json!({"name": "x"})
            ),
            [
                at("clocks.a.tempo", Code::BadDocument),
                at("clocks.b.tempo", Code::BadDocument),
                at("clocks.c.tempo", Code::NoSuchState),
                at("clocks.d.tempo", Code::BadDocument),
                at("clocks.e.tempo", Code::BadDocument)
            ]
        );
    }

    #[test]
    fn each_limit_is_refused_at_its_place() {
        let many: serde_json::Map<String, serde_json::Value> = (0..=MAX_CLOCKS)
            .map(|n| (format!("c{n}"), json!({})))
            .collect();
        assert_eq!(
            problems(&clocks(serde_json::Value::Object(many)), json!({})),
            [at("clocks", Code::TooLarge)],
            "the 17th clock"
        );
        let cue = json!({"at": 0, "do": [{"send": "x"}]});
        let cues: Vec<serde_json::Value> = (0..=MAX_CUES).map(|_| cue.clone()).collect();
        assert_eq!(
            problems(&clocks(json!({"song": {"cues": cues}})), json!({})),
            [at("clocks.song.cues", Code::TooLarge)],
            "the 257th cue"
        );
        let send = json!([{"send": "x"}]);
        assert_eq!(
            problems(
                &clocks(json!({"song": {"loop": [4, 4], "cues": [
                    {"at": 0, "do": send},
                    {"every": 1, "do": send},
                    {"every": 0.015625, "do": send},
                    {"every": 0.015, "do": send},
                    {"at": 1_000_001, "do": send},
                    {"every": 1, "from": -1_000_001, "do": send},
                    {"at": 1_000_000, "do": []},
                    {"at": 0, "do": [{"step": "gone"}]}
                ]}})),
                json!({})
            ),
            [
                at("clocks.song.loop", Code::BadDocument),
                at("clocks.song.cues[3].every", Code::BadDocument),
                at("clocks.song.cues[4].at", Code::BadDocument),
                at("clocks.song.cues[5].from", Code::BadDocument),
                at("clocks.song.cues[6].do", Code::BadDocument),
                at("clocks.song.cues[7].do[0].step", Code::NoSuchState)
            ]
        );
        let unbounded = Clocks(vec![(
            id("song"),
            Clock {
                tempo: None,
                looped: Some([f64::NEG_INFINITY, 4.0]),
                cues: vec![Cue {
                    when: CueAt::At(f64::NAN),
                    actions: vec![Action::Toggle(id("x"))],
                }],
            },
        )]);
        assert_eq!(
            problems(&unbounded, json!({"x": true})),
            [
                at("clocks.song.loop", Code::BadDocument),
                at("clocks.song.cues[0].at", Code::BadDocument)
            ],
            "a beat that is not finite"
        );
        assert_eq!(
            problems(
                &clocks(json!({"a": {}, "b": {"loop": [0, 1_000_000]}})),
                json!({})
            ),
            []
        );
    }

    #[test]
    fn a_clock_declared_twice_is_told_at_its_name() {
        let read: Clocks = serde_json::from_str(r#"{"song": {}, "song": {"tempo": 0}}"#).unwrap();
        assert_eq!(
            problems(&read, json!({})),
            [at("clocks.song", Code::BadDocument)]
        );
    }

    #[test]
    fn every_clock_an_item_an_action_or_a_node_names_must_be_declared() {
        let declared = clocks(
            json!({"song": {"cues": [{"at": 0, "do": [{"clock": "gone", "transport": "play"}]}]}}),
        );
        let actions: Vec<Action> = serde_json::from_value(json!([
            {"clock": "song", "transport": "toggle"},
            {"clock": "other", "seek": 0},
            {"set": {"bar": {"clock": "lost"}}},
            {"clock": "song", "seek": {"add": [{"clock": "far"}, 1]}}
        ]))
        .unwrap();
        let live: Live = serde_json::from_value(json!({"shown": {"playing": "away"}})).unwrap();
        let control: Control =
            serde_json::from_value(json!({"kind": "transport", "clock": "nowhere"})).unwrap();
        let item = id("play");
        let links = Links::default();
        let keys: Keys =
            serde_json::from_value(json!({"Space": [{"clock": "keyed", "transport": "toggle"}]}))
                .unwrap();
        let when: Vec<When> = serde_json::from_value(
            json!([{"changes": "x", "do": [{"clock": "followed", "seek": 0}]}]),
        )
        .unwrap();
        let layout: Node = serde_json::from_value(
            json!({"column": [{"item": "play", "live": {"shown": {"playing": "node"}}}]}),
        )
        .unwrap();
        let found: Vec<(String, Code)> = clock_use_problems(
            [(2, &item, actions.as_slice(), &links, &live, Some(&control))],
            Some(&layout),
            &keys,
            &when,
            &declared,
        )
        .into_iter()
        .map(|problem| (problem.at, problem.code))
        .collect();
        assert_eq!(
            found,
            [
                at("items[2].do[1].clock", Code::NoSuchClock),
                at("items[2].do[2].set.bar", Code::NoSuchClock),
                at("items[2].do[3].seek", Code::NoSuchClock),
                at("items[2].live.shown", Code::NoSuchClock),
                at("items[2].content.clock", Code::NoSuchClock),
                at("layout", Code::NoSuchClock),
                at("keys.Space[0].clock", Code::NoSuchClock),
                at("when[0].do[0].clock", Code::NoSuchClock),
                at("clocks.song.cues[0].do[0].clock", Code::NoSuchClock),
            ]
        );
        assert_eq!(
            item_clock_failure(&actions, &links, &live, Some(&control), |name| name
                .as_str()
                == "song")
            .map(|(at, failure)| (at, failure.code)),
            Some(("do[1].clock".to_owned(), Code::NoSuchClock))
        );
    }

    #[test]
    fn a_transport_plays_pauses_or_flips() {
        assert!(Transport::Play.plays(false) && Transport::Play.plays(true));
        assert!(!Transport::Pause.plays(false) && !Transport::Pause.plays(true));
        assert!(Transport::Toggle.plays(false) && !Transport::Toggle.plays(true));
        for transport in Transport::ALL {
            assert_eq!(Transport::named(transport.name()), Some(transport));
            assert_eq!(
                serde_json::to_value(transport).unwrap(),
                json!(transport.name())
            );
        }
        let now = ClockNow {
            playing: true,
            position: 12.0,
            tempo: Some(90.0),
        };
        assert_eq!(
            serde_json::to_value(now).unwrap(),
            json!({"playing": true, "position": 12, "tempo": 90})
        );
        let held = ClockNow { tempo: None, ..now };
        assert_eq!(
            serde_json::to_value(held).unwrap(),
            json!({"playing": true, "position": 12})
        );
    }

    #[test]
    fn a_loop_is_at_least_a_sixty_fourth_of_a_beat_long_and_one_shorter_is_none() {
        let short = clocks(json!({"song": {"loop": [0, 0.015]}}));
        assert_eq!(
            problems(&short, json!({})),
            [at("clocks.song.loop", Code::BadDocument)]
        );
        assert_eq!(short.get(&id("song")).unwrap().loop_range(), None);
        let least = clocks(json!({"song": {"loop": [-1, -0.984375]}}));
        assert_eq!(problems(&least, json!({})), []);
        assert_eq!(
            least.get(&id("song")).unwrap().loop_range(),
            Some((-1.0, -0.984375))
        );
    }
}
