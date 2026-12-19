//! What a board does by itself (canvas #42): its actions, run on its values in the frame they are set off, with no
//! agent attached. A list of actions comes from an item's `do`, as the person presses a button, presses the key that
//! sends in a field, or clicks another item; from a key the board binds, pressed while it is in front and no widget has
//! the keyboard; or from a `when` of the board, as a value it follows changes ([`Run`]). Each list runs in its order,
//! each action meeting the values as the actions before it left them ([`perform`]): a `set` to an expression computes
//! its value from them as it runs.
//!
//! The actions of the lists run together change one copy of the board's values, checked as the person's changes are
//! ([`Boards::change_values`]), which the board then takes, marked with where the lists came from ([`Source`]), as it
//! takes the person's ([`Boards::take_values`]): so a value an action sets is written at the end of the frame, and
//! makes no revision. A `send` records an event of the kind `send` for the board's session, by the same source, with
//! what ran it.
//!
//! After the person's or the stand-in's input in a pass, and after an agent's `state_set`, the `when`s of the board
//! whose values changed run, each once, in the document's order ([`follow`]). Their own changes set off no `when`, so
//! that no loop can form. A board without a `when` costs nothing here: its values are not copied to be compared.
//!
//! One trigger, with the `when`s it sets off, keeps to the caps of one [`Budget`]: so that no board floods its
//! session's events, nor holds up the frame.

use std::collections::HashSet;
use std::time::Instant;

use bevy::log::{debug, warn};
use symbios_canvas_protocol::clock::check_beats;
use symbios_canvas_protocol::{
    Action, HeldContent, Id, MAX_TRIGGER_ACTIONS, MAX_TRIGGER_SEND_BYTES, MAX_TRIGGER_SENDS, Point,
    SetTo, State, StateValue,
};

use crate::boards::{Boards, Source};
use crate::events::{EventLog, Happened};
use crate::picks::Picked;

/// What set a list of actions off, as the events its `send`s record say it.
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// An item's `do`, or a link of it: the item, the words the person saw on it, where on an image, a drawing or a
    /// scene the click fell, what on a scene it hit, and the link whose span was clicked.
    Item {
        /// The item.
        item: Id,
        /// A button's or a field's label, or another item's title; none when it shows none.
        label: Option<String>,
        /// Where a click on an image fell, `[x, y]` in the stored image's own pixels from its top left, on a drawing,
        /// in its units, or on a scene, on the surface it hit in the scene's metres; none for a click beside the
        /// image, the drawing or the scene, for one on a scene that hit nothing, and for every other item.
        point: Option<Point>,
        /// The shape of a drawing a click fell on, by its id or its innermost group's; none for a click on no shape
        /// with one, and for every other item.
        shape: Option<Id>,
        /// What a click on a scene hit besides where (canvas #23): the node, the point in its space, the normal and
        /// the glTF mesh's name; none for every other click.
        picked: Option<Picked>,
        /// The link of a styled text whose span was clicked, which runs its actions in place of the item's `do`; none
        /// for the `do`. Its words are `label`.
        link: Option<Id>,
    },
    /// A key the board binds, as the document binds it.
    Key(String),
    /// A `when` of the board, by the value it follows.
    When(Id),
    /// A cue of a clock of the board, by the clock, as it passed the cue's beat `at` (canvas #49).
    Cue {
        /// The clock.
        clock: Id,
        /// The cue's place among the clock's cues.
        index: usize,
        /// The beat of the cue it passed.
        at: f64,
        /// The instant of that beat, as the clock ran then; none when a change of its tempo since leaves it unknown
        /// (canvas #55). A stop among the actions acts as of it.
        beat: Option<Instant>,
    },
}

impl Trigger {
    /// What it is, as the log says it.
    fn said(&self) -> String {
        match self {
            Self::Item {
                item,
                link: Some(link),
                ..
            } => format!("the link `{link}` of item `{item}`"),
            Self::Item { item, .. } => format!("the `do` of item `{item}`"),
            Self::Key(key) => format!("the key `{key}`"),
            Self::When(name) => format!("the `when` on `{name}`"),
            Self::Cue { clock, at, .. } => format!("the cue at beat {at} of the clock `{clock}`"),
        }
    }
}

/// A list of actions to run, with what set it off.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// What set it off.
    pub trigger: Trigger,
    /// The actions, in their order.
    pub actions: Vec<Action>,
}

/// What one trigger has done: a press, a click, a key, a field's send, a stand-in's step, or an agent's `state_set`,
/// with the `when`s it sets off. It runs at most [`MAX_TRIGGER_ACTIONS`] actions, and records at most
/// [`MAX_TRIGGER_SENDS`] `send` events, whose values' JSON comes to at most [`MAX_TRIGGER_SEND_BYTES`]. Past any of
/// them, the rest of its actions do not run, and the log says which board and which trigger met which cap. A pass of
/// the person's or the stand-in's input is one trigger: the triggers of one pass, which are rarely more than one, share
/// its caps.
#[derive(Debug, Default)]
pub struct Budget {
    /// The actions run.
    actions: usize,
    /// The `send` events recorded.
    sends: usize,
    /// The bytes of JSON of their values.
    send_bytes: usize,
    /// Whether it met a cap, after which nothing more runs.
    spent: bool,
}

impl Budget {
    /// Whether it met a cap, so that nothing more of its trigger runs.
    pub fn spent(&self) -> bool {
        self.spent
    }

    /// Counts one action more, or says the cap it would pass.
    fn action(&mut self) -> Result<(), String> {
        if self.actions >= MAX_TRIGGER_ACTIONS {
            return Err(format!(
                "the cap of {MAX_TRIGGER_ACTIONS} actions one trigger runs"
            ));
        }
        self.actions += 1;
        Ok(())
    }

    /// Counts one `send` event more, whose values' JSON is `bytes` long, or says the cap it would pass.
    fn send(&mut self, bytes: usize) -> Result<(), String> {
        if self.sends >= MAX_TRIGGER_SENDS {
            return Err(format!(
                "the cap of {MAX_TRIGGER_SENDS} `send` events one trigger records"
            ));
        }
        if self.send_bytes.saturating_add(bytes) > MAX_TRIGGER_SEND_BYTES {
            return Err(format!(
                "the cap of {MAX_TRIGGER_SEND_BYTES} bytes of JSON the values of one trigger's `send` events carry"
            ));
        }
        self.sends += 1;
        self.send_bytes += bytes;
        Ok(())
    }
}

/// The values of the session's board before a change, for [`follow`] to compare with after it; none for a board
/// without a `when`, whose values need no copy, or for a board the session does not have.
pub fn before(boards: &Boards, session: &Id, board: &Id) -> Option<State> {
    boards
        .find(session, board)
        .filter(|found| !found.when.is_empty())
        .map(|found| found.values.clone())
}

/// Runs the actions of `runs` on the session's board, list by list and each in its order, set off by `source`, within
/// what is left of `budget`: they change one copy of the board's values ([`Boards::change_values`]), which the board
/// takes once they ran ([`Boards::take_values`]), and each `send` is an event of the session, by `source`, with the
/// values it names as they stand after the actions before it. An action the board refuses, as one that would take its
/// text past its caps, changes nothing, is told of in the log, and leaves the actions after it to run. Once the budget
/// meets a cap, no action more runs, and the log says so; the actions before it keep what they did. They act at the
/// instant the frame reads its clocks ([`Boards::clock_time`]).
pub fn perform(
    source: Source,
    session: &Id,
    board: &Id,
    runs: &[Run],
    budget: &mut Budget,
    boards: &mut Boards,
    events: &mut EventLog,
) {
    if budget.spent() || runs.is_empty() {
        return;
    }
    let Some(found) = boards.find(session, board) else {
        return;
    };
    let mut values = found.values.clone();
    // It acts at the instant the frame reads its clocks, so that it agrees with the cues that ran (canvas #89): its
    // expressions read the clocks then, its `clock`s move them then, and its `sound`s play and stop then, so that a
    // press that plays a sound and starts the clock whose first beat plays it sounds it once
    // ([`crate::sound::Placing::Same`]).
    let acts_at = boards.clock_time();
    'runs: for run in runs {
        for action in &run.actions {
            if let Err(cap) = budget.action() {
                spend(budget, source, session, board, &run.trigger, &cap);
                break 'runs;
            }
            let change: State = match action {
                // Each expression reads the values as the actions before this one left them: all of a `set`'s are
                // computed before any is set, so that one may swap two values.
                Action::Set(names) => names
                    .iter()
                    .filter_map(|(name, to)| match to {
                        SetTo::Value(value) => Some((name.clone(), value.clone())),
                        SetTo::Expression(expression) => {
                            let computed = expression.eval_with(
                                &|name| values.get(name),
                                &|clock| boards.clock_now(session, board, clock, acts_at),
                                &|item| Some(boards.sounds.sounding(session, board, item)),
                                &|key| boards.key_held(session, board, key),
                            );
                            if computed.is_none() {
                                debug!(
                                    "board {session}/{board}: the expression a `set` that {} set off sets `{name}` \
                                     to has no value, and `{name}` is left as it is",
                                    source.who()
                                );
                            }
                            Some((name.clone(), computed?))
                        }
                    })
                    .collect(),
                Action::Toggle(name) => match values.get(name) {
                    Some(StateValue::Bool(on)) => {
                        State::from([(name.clone(), StateValue::Bool(!on))])
                    }
                    _ => State::new(),
                },
                Action::Step {
                    value,
                    by,
                    min,
                    max,
                    wrap,
                } => match values.get(value) {
                    Some(StateValue::Number(number)) => State::from([(
                        value.clone(),
                        StateValue::Number(stepped(*number, *by, *min, *max, *wrap)),
                    )]),
                    _ => State::new(),
                },
                Action::Send {
                    what,
                    values: names,
                } => {
                    let carried: State = names
                        .iter()
                        .filter_map(|name| Some((name.clone(), values.get(name)?.clone())))
                        .collect();
                    let bytes = serde_json::to_vec(&carried).map_or(usize::MAX, |json| json.len());
                    if let Err(cap) = budget.send(bytes) {
                        spend(budget, source, session, board, &run.trigger, &cap);
                        break 'runs;
                    }
                    let (item, label, (point, shape), link, key, when, cue) = match &run.trigger {
                        Trigger::Item {
                            item,
                            label,
                            point,
                            shape,
                            link,
                            ..
                        } => (
                            Some(item.clone()),
                            label.clone(),
                            (*point, shape.clone()),
                            link.clone(),
                            None,
                            None,
                            None,
                        ),
                        Trigger::Key(key) => (
                            None,
                            None,
                            (None, None),
                            None,
                            Some(key.clone()),
                            None,
                            None,
                        ),
                        Trigger::When(name) => (
                            None,
                            None,
                            (None, None),
                            None,
                            None,
                            Some(name.clone()),
                            None,
                        ),
                        Trigger::Cue { clock, at, .. } => (
                            None,
                            None,
                            (None, None),
                            None,
                            None,
                            None,
                            Some((clock.clone(), *at)),
                        ),
                    };
                    let (clock, beat) = cue.unzip();
                    let picked = match &run.trigger {
                        Trigger::Item {
                            picked: Some(picked),
                            ..
                        } => Some(picked.clone()),
                        _ => None,
                    };
                    let at = picked
                        .as_ref()
                        .and_then(|picked| picked.at.map(Box::new));
                    events.append(
                        session,
                        board,
                        source,
                        Happened::Send {
                            what: what.clone(),
                            values: carried,
                            item,
                            label,
                            point,
                            shape,
                            node: picked.as_ref().and_then(|picked| picked.node.clone()),
                            normal: picked.as_ref().map(|picked| Box::new(picked.normal)),
                            mesh: picked
                                .and_then(|picked| picked.mesh)
                                .map(String::into_boxed_str),
                            link,
                            key,
                            when,
                            clock,
                            beat,
                            at,
                        },
                    );
                    continue;
                }
                // A seek first, to its number or to what its expression gives as the values and the clocks stand,
                // then the transport; an expression with no value seeks nowhere.
                Action::Clock {
                    clock,
                    seek,
                    transport,
                } => {
                    let to = seek.as_ref().and_then(|seek| {
                        let computed = seek.eval_with(
                            &|name| values.get(name),
                            &|clock| boards.clock_now(session, board, clock, acts_at),
                            &|item| Some(boards.sounds.sounding(session, board, item)),
                            &|key| boards.key_held(session, board, key),
                        );
                        match computed {
                            Some(StateValue::Number(beats)) if check_beats("seek", beats).is_ok() => Some(beats),
                            _ => {
                                debug!(
                                    "board {session}/{board}: the seek of the clock `{clock}` that {} set off gives no \
                                     number of beats, and the clock is not sought",
                                    source.who()
                                );
                                None
                            }
                        }
                    });
                    let moves = boards.clock_moves(session, board, clock);
                    if let Err(failure) = boards.move_clock(session, board, clock, to, *transport, acts_at) {
                        debug!(
                            "board {session}/{board}: a `clock` action {} set off is not taken: {}",
                            source.who(),
                            failure.message
                        );
                    } else if let Trigger::Cue { clock: cued, index, .. } = &run.trigger
                        && cued == clock
                        && boards.clock_moves(session, board, clock) != moves
                    {
                        // A cue that moved its own clock does not run again where it left it.
                        boards.cue_moved_clock(session, board, clock, *index);
                    }
                    continue;
                }
                // Played, stopped or flipped as the person allowed sound on the board, or refused before they did
                // ([`crate::sound::Sounds::ask_at`]). Only a direct press allows it: a `when`'s actions never do,
                // whatever set the `when` off. An item that is no sound of the board's plays nothing, though no
                // change leaves an action naming one.
                Action::Sound { item, transport } => {
                    let direct = !matches!(run.trigger, Trigger::When(_));
                    let beat = match run.trigger {
                        Trigger::Cue { beat, .. } => beat,
                        _ => None,
                    };
                    let held = boards
                        .find(session, board)
                        .and_then(|found| found.items.iter().find(|held| held.id == *item))
                        .filter(|held| matches!(held.content, HeldContent::Sound { .. }))
                        .cloned();
                    match held {
                        Some(held) => {
                            let asked = boards.sounds.ask_at(
                                (source, direct),
                                (session, board),
                                (&held, &values),
                                *transport,
                                acts_at,
                                beat,
                            );
                            debug!(
                                "board {session}/{board}: a `sound` action {} set off on `{item}`: {asked:?}",
                                source.who()
                            );
                        }
                        None => debug!(
                            "board {session}/{board}: a `sound` action {} set off names `{item}`, which is no sound \
                             item of the board now, and plays nothing",
                            source.who()
                        ),
                    }
                    continue;
                }
            };
            if change.is_empty() {
                continue;
            }
            if let Err(failure) = boards.change_values(session, board, &mut values, &change) {
                debug!(
                    "board {session}/{board}: a `{}` action {} set off is not taken: {}",
                    action.name(),
                    source.who(),
                    failure.message
                );
            }
        }
    }
    boards.take_values(source, session, board, values);
}

/// Marks `budget` spent, as `trigger`, set off by `source` on the session's board, met `cap`, and says so in the log.
fn spend(
    budget: &mut Budget,
    source: Source,
    session: &Id,
    board: &Id,
    trigger: &Trigger,
    cap: &str,
) {
    budget.spent = true;
    warn!(
        "board {session}/{board}: {}, which {} set off, met {cap}; the rest of its actions do not run",
        trigger.said(),
        source.who()
    );
}

/// Runs the `when`s of the session's board whose values differ from `before`, the board's values before the change
/// that set them off, each once, in the document's order, set off by `source`, within what is left of `budget`
/// ([`perform`]). The changes their actions make set off no `when`. A value that changed and changed back since
/// `before` sets off none.
pub fn follow(
    source: Source,
    session: &Id,
    board: &Id,
    before: &State,
    budget: &mut Budget,
    boards: &mut Boards,
    events: &mut EventLog,
) {
    if budget.spent() {
        return;
    }
    let Some(found) = boards.find(session, board) else {
        return;
    };
    let changed: HashSet<&Id> = found
        .values
        .iter()
        .filter(|(name, value)| before.get(*name) != Some(value))
        .map(|(name, _)| name)
        .collect();
    if changed.is_empty() {
        return;
    }
    let runs: Vec<Run> = found
        .when
        .iter()
        .filter(|follows| changed.contains(&follows.changes))
        .map(|follows| Run {
            trigger: Trigger::When(follows.changes.clone()),
            actions: follows.actions.clone(),
        })
        .collect();
    perform(source, session, board, &runs, budget, boards, events);
}

/// `number` with `by` added, 1 when not given: kept within `min` and `max` where given, or, when `wrap`, brought
/// within them first, as an agent may have set a number past them, and then gone round to `min` past `max` and to
/// `max` below `min`. The checks give a step that wraps both ends.
pub fn stepped(
    number: f64,
    by: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    wrap: bool,
) -> f64 {
    let by = by.unwrap_or(1.0);
    if wrap && let (Some(min), Some(max)) = (min, max) {
        let next = number.clamp(min, max) + by;
        return if next > max {
            min
        } else if next < min {
            max
        } else {
            next
        };
    }
    let next = number + by;
    let next = min.map_or(next, |min| next.max(min));
    max.map_or(next, |max| next.min(max))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use symbios_canvas_protocol::{By, EventKind, HeldItem, Keys, When};

    use super::*;
    use crate::boards::Document;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// A board `deck` of the session `s1` that declares `state` and follows `when`, with the event log it writes to.
    fn board(state: serde_json::Value, when: serde_json::Value) -> (Boards, EventLog) {
        let mut boards = Boards::default();
        let document = Document {
            title: "Deck".into(),
            items: Vec::<HeldItem>::new(),
            layout: None,
            state: serde_json::from_value(state).unwrap(),
            keys: Keys::default(),
            when: serde_json::from_value::<Vec<When>>(when).unwrap(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        boards
            .apply(&id("s1"), &id("deck"), document, false)
            .unwrap();
        (boards, EventLog::default())
    }

    fn run(trigger: Trigger, actions: serde_json::Value) -> Run {
        Run {
            trigger,
            actions: serde_json::from_value(actions).unwrap(),
        }
    }

    fn key(name: &str) -> Trigger {
        Trigger::Key(name.into())
    }

    fn values(boards: &Boards) -> serde_json::Value {
        serde_json::to_value(&boards.find(&id("s1"), &id("deck")).unwrap().values).unwrap()
    }

    fn perform_on(boards: &mut Boards, events: &mut EventLog, source: Source, run: &Run) {
        perform(
            source,
            &id("s1"),
            &id("deck"),
            std::slice::from_ref(run),
            &mut Budget::default(),
            boards,
            events,
        );
    }

    fn follow_on(boards: &mut Boards, events: &mut EventLog, source: Source, before: &State) {
        follow(
            source,
            &id("s1"),
            &id("deck"),
            before,
            &mut Budget::default(),
            boards,
            events,
        );
    }

    #[test]
    fn a_set_sets_each_value_it_names_and_leaves_the_rest() {
        let (mut boards, mut events) =
            board(json!({"mode": "view", "count": 3, "on": false}), json!([]));

        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(key("N"), json!([{"set": {"mode": "edit", "on": true}}])),
        );

        assert_eq!(
            values(&boards),
            json!({"count": 3, "mode": "edit", "on": true})
        );
        assert!(
            events.page(&id("s1"), 0, None).events.is_empty(),
            "a set sends nothing"
        );
        assert!(
            boards.has_unsaved(),
            "written at the end of the frame, as the person's changes are"
        );
    }

    #[test]
    fn a_set_to_an_expression_reads_the_values_as_the_actions_before_it_left_them_before_it_sets_any()
     {
        let long = "x".repeat(40_000);
        let (mut boards, mut events) = board(
            json!({"a": 1, "b": 2, "count": 3, "label": "", "ratio": 5, "long": long}),
            json!([]),
        );

        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(
                key("N"),
                json!([
                    {"set": {"count": {"add": [{"value": "count"}, 2]}}},
                    // Both read the values before the `set`, so the two swap.
                    {"set": {"a": {"value": "b"}, "b": {"value": "a"}}},
                    {"set": {
                        "label": {"format": ["{} of {{{}}}", {"value": "count"}, {"div": [{"value": "a"}, 4]}]},
                        "ratio": {"div": [{"value": "ratio"}, 0]},
                    }},
                    // Past a text value's cap: no value, and `long` is left as it is.
                    {"set": {"long": {"format": ["{}{}", {"value": "long"}, {"value": "long"}]}}},
                ]),
            ),
        );

        assert_eq!(
            values(&boards),
            json!({"a": 2, "b": 1, "count": 5, "label": "5 of {0.5}", "ratio": 0, "long": long})
        );
    }

    #[test]
    fn a_toggle_flips_true_or_false() {
        let (mut boards, mut events) = board(json!({"on": false}), json!([]));
        let flip = run(key("T"), json!([{"toggle": "on"}]));

        perform_on(&mut boards, &mut events, Source::Person, &flip);
        let once = values(&boards);
        perform_on(&mut boards, &mut events, Source::Person, &flip);

        assert_eq!(once, json!({"on": true}));
        assert_eq!(values(&boards), json!({"on": false}));
    }

    #[test]
    fn a_step_adds_by_and_stays_within_its_ends() {
        let (mut boards, mut events) = board(json!({"slide": 1}), json!([]));
        let next = run(
            key("ArrowRight"),
            json!([{"step": "slide", "min": 0, "max": 2}]),
        );
        let back = run(
            key("ArrowLeft"),
            json!([{"step": "slide", "by": -1, "min": 0, "max": 2}]),
        );

        let mut seen = Vec::new();
        for turn in [&next, &next, &back, &back, &back] {
            perform_on(&mut boards, &mut events, Source::Person, turn);
            seen.push(values(&boards)["slide"].clone());
        }

        assert_eq!(seen, [json!(2), json!(2), json!(1), json!(0), json!(0)]);
        assert_eq!(stepped(1.0, Some(0.25), None, Some(1.1), false), 1.1);
        assert_eq!(stepped(-5.0, None, None, None, false), -4.0);
    }

    #[test]
    fn a_step_that_wraps_goes_round_to_the_other_end() {
        let (mut boards, mut events) = board(json!({"slide": 1}), json!([]));
        let next = run(
            key("ArrowRight"),
            json!([{"step": "slide", "min": 0, "max": 2, "wrap": true}]),
        );
        let back = run(
            key("ArrowLeft"),
            json!([{"step": "slide", "by": -1, "min": 0, "max": 2, "wrap": true}]),
        );

        let mut seen = Vec::new();
        for turn in [&next, &next, &next, &back, &back] {
            perform_on(&mut boards, &mut events, Source::Person, turn);
            seen.push(values(&boards)["slide"].clone());
        }

        assert_eq!(seen, [json!(2), json!(0), json!(1), json!(0), json!(2)]);
        // From outside its range, as an agent may set it, a wrapping step starts from the end it is nearest.
        assert_eq!(stepped(5.0, Some(-1.0), Some(0.0), Some(2.0), true), 1.0);
        assert_eq!(stepped(5.0, None, Some(0.0), Some(2.0), true), 0.0);
        assert_eq!(stepped(-3.0, Some(1.0), Some(0.0), Some(2.0), true), 1.0);
        assert_eq!(stepped(-3.0, Some(-1.0), Some(0.0), Some(2.0), true), 2.0);
    }

    #[test]
    fn a_send_carries_the_values_as_the_actions_before_it_left_them_and_what_ran_it() {
        let (mut boards, mut events) = board(json!({"text": "hello", "count": 0}), json!([]));
        let note = run(
            Trigger::Item {
                link: None,
                item: id("box"),
                label: Some("Note".into()),
                point: Some(Point::Pixel([12, 34])),
                shape: None,
                picked: None,
            },
            json!([
                {"step": "count"},
                {"send": "note", "values": ["text", "count"]},
                {"set": {"text": ""}}
            ]),
        );

        perform_on(&mut boards, &mut events, Source::StandIn, &note);
        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(key("Ctrl+S"), json!([{"send": "save"}])),
        );

        let page = events.page(&id("s1"), 0, None);
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.events[0].by, By::StandIn);
        assert_eq!(
            page.events[0].what,
            EventKind::Send {
                link: None,
                what: id("note"),
                values: serde_json::from_value(json!({"text": "hello", "count": 1})).unwrap(),
                item: Some(id("box")),
                label: Some("Note".into()),
                point: Some(Point::Pixel([12, 34])),
                shape: None,
                node: None,
                normal: None,
                mesh: None,
                key: None,
                when: None,
                clock: None,
                beat: None,
                at: None,
            }
        );
        assert_eq!(page.events[1].by, By::Person);
        assert_eq!(
            serde_json::to_value(&page.events[1]).unwrap()["payload"],
            json!({"what": "save", "values": {}, "key": "Ctrl+S"})
        );
        assert_eq!(
            values(&boards),
            json!({"count": 1, "text": ""}),
            "the actions after the send ran"
        );
    }

    #[test]
    fn an_action_the_board_refuses_changes_nothing_and_leaves_the_rest_to_run() {
        let (mut boards, mut events) = board(json!({"note": "", "count": 0}), json!([]));
        // A text past a value's cap, which the board's checks refuse in a document, and the board refuses here.
        let long = "w".repeat(symbios_canvas_protocol::MAX_STATE_TEXT_BYTES + 1);
        let actions = vec![
            json!({"set": {"note": "fine"}}),
            json!({"set": {"note": long}}),
            json!({"step": "count"}),
        ];

        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(key("N"), json!(actions)),
        );

        assert_eq!(values(&boards), json!({"count": 1, "note": "fine"}));
    }

    #[test]
    fn a_when_runs_as_its_value_changes_whoever_changed_it_and_says_so_in_by() {
        let when = json!([{"changes": "slide", "do": [{"send": "turned", "values": ["slide"]}]}]);
        for (source, by) in [
            (Source::Person, By::Person),
            (Source::StandIn, By::StandIn),
            (Source::Agent, By::Agent),
        ] {
            let (mut boards, mut events) = board(json!({"slide": 0, "other": 0}), when.clone());
            let before = super::before(&boards, &id("s1"), &id("deck")).unwrap();
            if source == Source::Agent {
                boards
                    .set_state(
                        &id("s1"),
                        &id("deck"),
                        &serde_json::from_value(json!({"slide": 1})).unwrap(),
                    )
                    .unwrap();
            } else {
                boards
                    .operate(
                        source,
                        &id("s1"),
                        &id("deck"),
                        &serde_json::from_value(json!({"slide": 1})).unwrap(),
                    )
                    .unwrap();
            }

            follow_on(&mut boards, &mut events, source, &before);

            let page = events.page(&id("s1"), 0, None);
            assert_eq!(page.events.len(), 1, "{source:?}");
            assert_eq!(page.events[0].by, by);
            assert_eq!(
                serde_json::to_value(&page.events[0]).unwrap()["payload"],
                json!({"what": "turned", "values": {"slide": 1}, "when": "slide"})
            );
        }
    }

    #[test]
    fn a_when_runs_once_for_a_change_by_an_action_and_its_own_changes_set_off_no_when() {
        let when = json!([
            {"changes": "slide", "do": [{"step": "turns"}, {"send": "turned", "values": ["slide", "turns"]}]},
            {"changes": "turns", "do": [{"send": "counted"}, {"set": {"slide": 0}}]},
            {"changes": "other", "do": [{"send": "never"}]}
        ]);
        let (mut boards, mut events) = board(json!({"slide": 0, "turns": 0, "other": 0}), when);
        let before = super::before(&boards, &id("s1"), &id("deck")).unwrap();

        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(key("ArrowRight"), json!([{"step": "slide"}])),
        );
        follow_on(&mut boards, &mut events, Source::Person, &before);

        let page = events.page(&id("s1"), 0, None);
        let sent: Vec<serde_json::Value> = page
            .events
            .iter()
            .map(|event| serde_json::to_value(event).unwrap()["payload"]["what"].clone())
            .collect();
        // The `when` on `turns` does not run: `turns` changed only by a `when`'s action.
        assert_eq!(sent, [json!("turned")]);
        assert_eq!(values(&boards), json!({"other": 0, "slide": 1, "turns": 1}));
        // A board without a `when` keeps no copy of its values.
        let (plain, _) = board(json!({"slide": 0}), json!([]));
        assert_eq!(super::before(&plain, &id("s1"), &id("deck")), None);
    }

    /// What the events of the session `s1` say, in their order: each kind, and a send's `what`.
    fn said(events: &mut EventLog) -> Vec<String> {
        events
            .page(&id("s1"), 0, None)
            .events
            .iter()
            .map(|event| match &event.what {
                EventKind::Send { what, .. } => format!("send {what}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn one_state_set_whose_whens_would_send_thousands_records_the_capped_sends_and_keeps_the_events_before()
     {
        // The board that flooded the log: 100 `when`s on one name, each of 32 sends.
        let sends: Vec<serde_json::Value> = (0..symbios_canvas_protocol::MAX_ACTIONS)
            .map(|n| json!({"send": format!("s{n}"), "values": ["slide"]}))
            .collect();
        let when: Vec<serde_json::Value> = (0..symbios_canvas_protocol::MAX_WHENS)
            .map(|_| json!({"changes": "slide", "do": sends}))
            .collect();
        let (mut boards, mut events) = board(json!({"slide": 0}), json!(when));
        for n in 0..3 {
            perform_on(
                &mut boards,
                &mut events,
                Source::Person,
                &run(key("N"), json!([{"send": format!("before{n}")}])),
            );
        }
        let before = super::before(&boards, &id("s1"), &id("deck")).unwrap();

        boards
            .set_state(
                &id("s1"),
                &id("deck"),
                &serde_json::from_value(json!({"slide": 1})).unwrap(),
            )
            .unwrap();
        let mut budget = Budget::default();
        follow(
            Source::Agent,
            &id("s1"),
            &id("deck"),
            &before,
            &mut budget,
            &mut boards,
            &mut events,
        );

        // The three before, then the first 8 sends of the first `when`, and nothing of the rest.
        let mut expected: Vec<String> = (0..3).map(|n| format!("send before{n}")).collect();
        expected.extend((0..MAX_TRIGGER_SENDS).map(|n| format!("send s{n}")));
        assert_eq!(expected.len(), 3 + 8);
        assert_eq!(said(&mut events), expected);
        assert!(budget.spent());
        assert_eq!(
            events.page(&id("s1"), 0, None).dropped,
            0,
            "no earlier event went"
        );
    }

    #[test]
    fn the_actions_of_one_trigger_stop_at_the_cap_and_the_ones_before_it_keep_what_they_did() {
        let (mut boards, mut events) = board(json!({"n": 0, "after": false}), json!([]));
        let steps: Vec<serde_json::Value> = (0..symbios_canvas_protocol::MAX_ACTIONS)
            .map(|_| json!({"step": "n"}))
            .collect();
        // More lists of steps than the cap of one trigger, then a toggle that does not run.
        let lists = MAX_TRIGGER_ACTIONS / symbios_canvas_protocol::MAX_ACTIONS + 1;
        let mut runs: Vec<Run> = (0..lists).map(|_| run(key("N"), json!(steps))).collect();
        runs.push(run(key("N"), json!([{"toggle": "after"}])));
        let mut budget = Budget::default();

        perform(
            Source::Person,
            &id("s1"),
            &id("deck"),
            &runs,
            &mut budget,
            &mut boards,
            &mut events,
        );

        assert_eq!(
            values(&boards),
            json!({"after": false, "n": MAX_TRIGGER_ACTIONS})
        );
        assert!(budget.spent());
        // A spent budget runs nothing more of its trigger, a `when` neither.
        perform(
            Source::Person,
            &id("s1"),
            &id("deck"),
            &[run(key("N"), json!([{"toggle": "after"}]))],
            &mut budget,
            &mut boards,
            &mut events,
        );
        assert_eq!(values(&boards)["after"], json!(false));
    }

    #[test]
    fn the_sends_of_one_trigger_stop_before_their_values_pass_the_bytes_they_carry_together() {
        // Sixteen texts of 64,000 bytes, near a board's text cap, which one send carries whole within the bytes of
        // one trigger, and a second would take past them.
        let names: Vec<String> = (0..16).map(|n| format!("t{n:02}")).collect();
        let state: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| (name.clone(), json!("w".repeat(64_000))))
            .chain([("after".to_owned(), json!(false))])
            .collect();
        let (mut boards, mut events) = board(json!(state), json!([]));

        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(
                key("N"),
                json!([
                    {"send": "first", "values": names},
                    {"send": "second", "values": names},
                    {"toggle": "after"}
                ]),
            ),
        );

        assert_eq!(said(&mut events), ["send first"]);
        assert_eq!(values(&boards)["after"], json!(false));
    }

    #[test]
    fn the_actions_of_a_run_change_one_copy_of_the_values_and_a_refused_one_leaves_it_as_it_was() {
        let (mut boards, mut events) = board(json!({"note": "", "count": 0}), json!([]));
        let near = "w".repeat(symbios_canvas_protocol::MAX_STATE_TEXT_BYTES);
        let mut copy = boards.find(&id("s1"), &id("deck")).unwrap().values.clone();
        let set = |name: &str, value: serde_json::Value| -> State {
            serde_json::from_value(json!({name: value})).unwrap()
        };

        boards
            .change_values(&id("s1"), &id("deck"), &mut copy, &set("note", json!(near)))
            .unwrap();
        let refused =
            boards.change_values(&id("s1"), &id("deck"), &mut copy, &set("count", json!("x")));
        let taken = boards.take_values(Source::Person, &id("s1"), &id("deck"), copy.clone());

        assert!(refused.is_err());
        assert_eq!(copy[&id("count")], StateValue::Number(0.0));
        assert!(taken && boards.has_unsaved());
        assert_eq!(values(&boards)["note"], json!(near));
        assert!(!boards.take_values(Source::Person, &id("s1"), &id("deck"), copy));
        assert!(said(&mut events).is_empty());
    }

    #[test]
    fn a_when_never_allows_sound_whoever_set_it_off_and_a_key_the_board_binds_does() {
        let dir = crate::control::tests::TestDir::new("actions-sound");
        let store = crate::store::Store::open(&dir.join("store"), 1 << 20).unwrap();
        let item: symbios_canvas_protocol::Item = serde_json::from_value(
            json!({"id": "chime", "content": {"kind": "sound", "tone": {"shape": "click"}}}),
        )
        .unwrap();
        let mut boards = Boards::default();
        let document = Document {
            title: "Deck".into(),
            items: vec![crate::items::keep(&store, &item).unwrap()],
            layout: None,
            state: serde_json::from_value(json!({"on": false})).unwrap(),
            keys: serde_json::from_value(
                json!({"Space": [{"sound": "chime", "transport": "play"}]}),
            )
            .unwrap(),
            when: serde_json::from_value(
                json!([{"changes": "on", "do": [{"sound": "chime", "transport": "play"}]}]),
            )
            .unwrap(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        boards
            .apply(&id("s1"), &id("deck"), document, false)
            .unwrap();
        let mut events = EventLog::default();
        let (s1, deck, chime) = (id("s1"), id("deck"), id("chime"));
        let flip = |on: bool| State::from([(id("on"), StateValue::Bool(on))]);

        // The person's own change of a value sets the `when` off, and so does the stand-in's: it plays nothing on a
        // board where sound is not allowed yet, and the board asks.
        for (source, on) in [(Source::Person, true), (Source::StandIn, false)] {
            crate::ui::take(
                source,
                &s1,
                &deck,
                (flip(on), Vec::new(), Vec::new()),
                &mut boards,
                &mut events,
            );
            assert_eq!(values(&boards)["on"], json!(on), "{source:?}");
            assert!(!boards.sounds.sounding(&s1, &deck, &chime), "{source:?}");
            assert!(!boards.sounds.allowed(&s1, &deck), "{source:?}");
            assert!(boards.sounds.asks(&s1, &deck), "{source:?}");
        }

        // A key the board binds, pressed by the person, allows sound on it, and plays.
        crate::ui::take(
            Source::Person,
            &s1,
            &deck,
            (
                State::new(),
                Vec::new(),
                vec![run(
                    key("Space"),
                    json!([{"sound": "chime", "transport": "play"}]),
                )],
            ),
            &mut boards,
            &mut events,
        );
        assert!(boards.sounds.allowed(&s1, &deck) && !boards.sounds.asks(&s1, &deck));
        assert!(boards.sounds.sounding(&s1, &deck, &chime));

        // Once allowed, a `when` plays as any list of actions does.
        perform_on(
            &mut boards,
            &mut events,
            Source::Person,
            &run(
                key("Space"),
                json!([{"sound": "chime", "transport": "stop"}]),
            ),
        );
        assert!(!boards.sounds.sounding(&s1, &deck, &chime));
        crate::ui::take(
            Source::Person,
            &s1,
            &deck,
            (flip(true), Vec::new(), Vec::new()),
            &mut boards,
            &mut events,
        );
        assert!(boards.sounds.sounding(&s1, &deck, &chime));
    }
}
