//! The moments of a snapshot (canvas #51): a board drawn as it would stand at a position of its clocks and with
//! values of its state, without moving the board the person sees. An agent cannot watch a board move; it reads a
//! movement from pictures, a strip of moments side by side (docs/plan.md, use 3).
//!
//! A [`Moment`] gives positions in beats by clock name, and values by name; what it leaves out stands as it stands now.
//! A snapshot carries 1 to [`MAX_MOMENTS`] of them. [`check_moments`] checks their own shape, each problem at its
//! place, such as `moments[2].clocks.song`, and [`check_moments_on`] checks them against the board they are drawn of:
//! its clocks, the names its state declares, and their types. The canvas checks both before anything is drawn, and
//! the command line the first before it sends the call.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::clock::{check_beats, no_such_clock};
use crate::{Clocks, Code, Failure, Id, State, StateValue, check_state_len};

/// The most moments one snapshot draws: a strip of more would be too small to read in the largest picture.
pub const MAX_MOMENTS: usize = 16;

/// The most characters of a strip's band, which names its moment on one line: past them, a long value is cut
/// ([`Moment::words`]).
pub const MAX_BAND_CHARS: usize = 120;

/// One moment of a snapshot: the board as it would stand with its clocks at `clocks` and its state with `state` in
/// place. A clock it leaves out stands where it stands now, and a name it leaves out has the value it has now; whether
/// a clock plays reads as it does now.
///
/// ```json
/// {"clocks": {"song": 8}, "state": {"bar": 2}}
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    /// Positions in beats, by the name of a clock the board's document declares, each within
    /// [`MAX_BEATS`](crate::clock::MAX_BEATS) either side of 0, taken as a seek takes one: a loop wraps it, and one
    /// below 0 is a count-in.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "positions",
        serialize_with = "write_positions"
    )]
    pub clocks: BTreeMap<Id, f64>,
    /// Values by name, each of its name's type, as `state_set` gives them.
    #[serde(
        default,
        skip_serializing_if = "State::is_empty",
        deserialize_with = "crate::state::names"
    )]
    pub state: State,
}

impl Moment {
    /// The words that name it in a strip's band: each clock with its position as given, then each name `=` its value,
    /// such as `song 8, bar=2`; `now` for a moment that gives neither. They are one line of at most
    /// [`MAX_BAND_CHARS`] characters, each line end or other control character a space, and past the most, the
    /// first of them and `...`, so that a long text value costs the band no more than it shows.
    pub fn words(&self) -> String {
        let clocks = self
            .clocks
            .iter()
            .map(|(clock, beats)| format!("{clock} {}", number(*beats)));
        let values = self.state.iter().map(|(name, value)| {
            let value = match value {
                StateValue::Number(number) => self::number(*number),
                StateValue::Bool(value) => value.to_string(),
                StateValue::Text(text) => text.clone(),
            };
            format!("{name}={value}")
        });
        let words: Vec<String> = clocks.chain(values).collect();
        if words.is_empty() {
            "now".to_owned()
        } else {
            one_line(&words.join(", "))
        }
    }
}

/// `words` as one line of at most [`MAX_BAND_CHARS`] characters: each line end or other control character a space,
/// and past the most, the first of them and `...`.
fn one_line(words: &str) -> String {
    let line = words.chars().map(|character| {
        if character.is_control() {
            ' '
        } else {
            character
        }
    });
    if words.chars().count() <= MAX_BAND_CHARS {
        return line.collect();
    }
    let mut cut: String = line.take(MAX_BAND_CHARS - 3).collect();
    cut.push_str("...");
    cut
}

/// A number as a value of a board's state is written: a whole number as one, `8` and never `8.0`.
fn number(number: f64) -> String {
    serde_json::to_string(&StateValue::Number(number)).unwrap_or_else(|_| number.to_string())
}

/// Writes positions as a value of a board's state is written: a whole number as one.
fn write_positions<S: Serializer>(
    positions: &BTreeMap<Id, f64>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(
        positions
            .iter()
            .map(|(clock, beats)| (clock, StateValue::Number(*beats))),
    )
}

/// Reads a moment's `clocks`, an object of positions by clock name: a name given twice is refused rather than read
/// as its last position, and reading stops at the first past [`MAX_CLOCKS`](crate::MAX_CLOCKS), as a board declares
/// no more clocks.
fn positions<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<Id, f64>, D::Error> {
    struct Positions;

    impl<'de> Visitor<'de> for Positions {
        type Value = BTreeMap<Id, f64>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object of positions in beats, each by a clock's name")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut positions = BTreeMap::new();
            while let Some(clock) = map.next_key::<Id>()? {
                if positions.len() == crate::MAX_CLOCKS {
                    return Err(de::Error::custom(format!(
                        "a moment gives at most {} clocks, as many as a board declares",
                        crate::MAX_CLOCKS
                    )));
                }
                if positions.contains_key(&clock) {
                    return Err(de::Error::custom(format!(
                        "the clock `{clock}` is given twice"
                    )));
                }
                positions.insert(clock, map.next_value::<f64>()?);
            }
            Ok(positions)
        }
    }

    deserializer.deserialize_map(Positions)
}

/// Reads a snapshot's `moments`, a list, and stops at the first past [`MAX_MOMENTS`], so that a long list costs no
/// more than reading that many.
pub(crate) fn capped<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Moment>>, D::Error> {
    struct Moments;

    impl<'de> Visitor<'de> for Moments {
        type Value = Vec<Moment>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of moments")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut moments = Vec::new();
            while moments.len() < MAX_MOMENTS {
                match seq.next_element()? {
                    Some(moment) => moments.push(moment),
                    None => return Ok(moments),
                }
            }
            // The first past the cap is refused as one too many, whatever it holds: it is not read as a moment.
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::custom(too_many_moments().message));
            }
            Ok(moments)
        }
    }

    deserializer.deserialize_seq(Moments).map(Some)
}

/// The failure for a snapshot of more moments than [`MAX_MOMENTS`], at the first past them.
fn too_many_moments() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!("moments[{MAX_MOMENTS}]: a snapshot draws at most {MAX_MOMENTS} moments"),
        format!(
            "ask for at most {MAX_MOMENTS} moments at once, and for the rest in a snapshot of their own"
        ),
    )
}

/// The failure for a read that stopped where a snapshot's moments passed [`MAX_MOMENTS`], when `error` is that.
pub(crate) fn moments_cap_failure(error: &serde_json::Error) -> Option<Failure> {
    let message = error.to_string();
    Some(too_many_moments())
        .filter(|failure| message.starts_with(&failure.message))
        .map(|failure| Failure { message, ..failure })
}

/// `failure` at `at`, its place in the call: its message starts with the place, as a document's first problem is
/// named in its failure's message.
fn at(at: &str, failure: Failure) -> Failure {
    Failure {
        message: format!("{at}: {}", failure.message),
        ..failure
    }
}

/// Whether `moments`, a snapshot's, keep their own shape, whatever board they are drawn of: 1 to [`MAX_MOMENTS`] of
/// them, none at `moments` [`Code::BadRequest`] and past them [`Code::TooLarge`] at the first past; each position
/// finite and within [`MAX_BEATS`](crate::clock::MAX_BEATS) either side of 0, [`Code::BadRequest`] at its place,
/// such as `moments[2].clocks.song`; and each value within its caps ([`StateValue::check`]), at its place, such as
/// `moments[0].state.bar`. The first problem found fails, its place leading its message.
pub fn check_moments(moments: &[Moment]) -> Result<(), Failure> {
    if moments.is_empty() {
        return Err(at(
            "moments",
            Failure::new(
                Code::BadRequest,
                "the snapshot's `moments` names no moment",
                "give 1 to 16 moments, or leave `moments` out for a picture of the board as it stands now",
            ),
        ));
    }
    if moments.len() > MAX_MOMENTS {
        return Err(too_many_moments());
    }
    for (index, moment) in moments.iter().enumerate() {
        for (clock, beats) in &moment.clocks {
            check_beats("the position", *beats).map_err(|failure| {
                at(
                    &format!("moments[{index}].clocks.{clock}"),
                    Failure {
                        code: Code::BadRequest,
                        ..failure
                    },
                )
            })?;
        }
        for (name, value) in &moment.state {
            value.check(name.as_str()).map_err(|failure| {
                let code = match failure.code {
                    Code::TooLarge => Code::TooLarge,
                    _ => Code::BadRequest,
                };
                at(
                    &format!("moments[{index}].state.{name}"),
                    Failure { code, ..failure },
                )
            })?;
        }
    }
    Ok(())
}

/// Whether `moments`, a snapshot's of the board `board`, fit that board: each clock one its document declares,
/// `clocks`, [`Code::NoSuchClock`] otherwise; each name one its state declares, `declared` giving each name's starting
/// value, [`Code::NoSuchState`] otherwise; each value of its name's type, [`Code::BadRequest`] otherwise; and the
/// board's values now, `values`, with a moment's in place, within
/// [`MAX_STATE_BYTES`](crate::MAX_STATE_BYTES) of text together, [`Code::TooLarge`] at the moment's `state`. Each at
/// its place, as [`check_moments`] says them; the first problem found fails.
pub fn check_moments_on(
    moments: &[Moment],
    board: &Id,
    clocks: &Clocks,
    declared: &State,
    values: &State,
) -> Result<(), Failure> {
    for (index, moment) in moments.iter().enumerate() {
        for clock in moment.clocks.keys() {
            if !clocks.has(clock) {
                return Err(at(
                    &format!("moments[{index}].clocks.{clock}"),
                    no_such_clock("the snapshot's moment", clock),
                ));
            }
        }
        for (name, value) in &moment.state {
            let place = format!("moments[{index}].state.{name}");
            let Some(start) = declared.get(name) else {
                return Err(at(
                    &place,
                    Failure::new(
                        Code::NoSuchState,
                        format!("board `{board}` declares no `{name}` in its state"),
                        format!("`canvas state get {board}` lists the names the board declares"),
                    ),
                ));
            };
            if start.type_of() != value.type_of() {
                return Err(at(
                    &place,
                    Failure::new(
                        Code::BadRequest,
                        format!(
                            "`{name}` is {}, and this value is {}",
                            start.type_of().a_value(),
                            value.type_of().a_value()
                        ),
                        format!(
                            "give `{name}` {}, the type of the starting value its document declares",
                            start.type_of().a_value()
                        ),
                    ),
                ));
            }
        }
        if !moment.state.is_empty() {
            let mut then = values.clone();
            then.extend(
                moment
                    .state
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
            check_state_len(
                &format!("the values of board `{board}` at this moment would hold"),
                then.values(),
            )
            .map_err(|failure| at(&format!("moments[{index}].state"), failure))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn moment(json: serde_json::Value) -> Moment {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_moment_reads_back_as_it_was_written_and_names_itself_in_words() {
        for wire in [
            json!({}),
            json!({"clocks": {"song": 8}}),
            json!({"clocks": {"song": -4, "talk": 2.5}, "state": {"bar": 2, "key": "A minor", "on": true}}),
            json!({"state": {"bar": 0.25}}),
        ] {
            let read = moment(wire.clone());
            assert_eq!(serde_json::to_value(&read).unwrap(), wire);
        }
        assert_eq!(moment(json!({})).words(), "now");
        assert_eq!(
            moment(json!({"clocks": {"song": 8}, "state": {"bar": 2}})).words(),
            "song 8, bar=2"
        );
        assert_eq!(
            moment(json!({"clocks": {"song": -4.5, "talk": 16}, "state": {"key": "A minor", "on": false}}))
                .words(),
            "song -4.5, talk 16, key=A minor, on=false"
        );
        // One line, however long a value is or how many lines it holds: its line ends and tabs as spaces, and past
        // the most characters, the first of them and an ellipsis of three dots.
        assert_eq!(
            moment(json!({"state": {"words": "two\nlines\tand a tab"}})).words(),
            "words=two lines and a tab"
        );
        let long =
            moment(json!({"clocks": {"song": 8}, "state": {"words": "é".repeat(65_536 / 2)}}))
                .words();
        assert_eq!(long.chars().count(), MAX_BAND_CHARS);
        assert!(long.starts_with("song 8, words=éé"), "{long}");
        assert!(long.ends_with("é..."), "{long}");
        let most = format!("song 8, words={}", "a".repeat(MAX_BAND_CHARS - 14));
        assert_eq!(most.chars().count(), MAX_BAND_CHARS);
        assert_eq!(
            moment(
                json!({"clocks": {"song": 8}, "state": {"words": "a".repeat(MAX_BAND_CHARS - 14)}})
            )
            .words(),
            most,
            "a line of the most characters is whole"
        );
        // A whole number written with a point is the same number, and is written without it.
        assert_eq!(
            serde_json::to_value(moment(json!({"clocks": {"song": 8.0}}))).unwrap(),
            json!({"clocks": {"song": 8}})
        );
    }

    #[test]
    fn a_moment_that_does_not_read_is_refused_with_why() {
        for (line, says) in [
            (
                r#"{"clocks": {"song": 1, "song": 2}}"#,
                "the clock `song` is given twice",
            ),
            (
                r#"{"state": {"bar": 1, "bar": 2}}"#,
                "the name `bar` is given twice",
            ),
            (r#"{"clocks": {"song": "8"}}"#, "invalid type"),
            (r#"{"clocks": {"not an id": 8}}"#, "an id"),
            (r#"{"state": {"bar": null}}"#, "a value of a board's state"),
            (r#"{"at": 8}"#, "unknown field `at`"),
        ] {
            let error = serde_json::from_str::<Moment>(line)
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{line}: {error}");
        }
        let past: String = (0..=crate::MAX_CLOCKS)
            .map(|index| format!(r#""c{index}": {index}"#))
            .collect::<Vec<_>>()
            .join(", ");
        let many =
            serde_json::from_str::<Moment>(&format!(r#"{{"clocks": {{{past}}}}}"#)).unwrap_err();
        assert!(many.to_string().contains("at most 16 clocks"), "{many}");
    }

    #[test]
    fn the_shape_of_moments_is_checked_each_problem_at_its_place() {
        let fine = [
            moment(json!({"clocks": {"song": 1_000_000}})),
            moment(json!({"clocks": {"song": -1_000_000}})),
        ];
        assert_eq!(check_moments(&fine), Ok(()));
        assert_eq!(check_moments(&vec![Moment::default(); MAX_MOMENTS]), Ok(()));

        let none = check_moments(&[]).unwrap_err();
        assert_eq!(none.code, Code::BadRequest);
        assert!(none.message.starts_with("moments: "), "{}", none.message);

        let past = check_moments(&vec![Moment::default(); MAX_MOMENTS + 1]).unwrap_err();
        assert_eq!(past.code, Code::TooLarge);
        assert!(
            past.message.starts_with("moments[16]: "),
            "{}",
            past.message
        );

        let mut far = vec![Moment::default(); 3];
        far[2].clocks.insert(id("song"), 1_000_000.5);
        let far = check_moments(&far).unwrap_err();
        assert_eq!(far.code, Code::BadRequest);
        assert!(
            far.message.starts_with("moments[2].clocks.song: "),
            "{}",
            far.message
        );
        assert!(far.message.contains("1000000"), "{}", far.message);

        let long = moment(json!({"state": {"words": "w".repeat(crate::MAX_STATE_TEXT_BYTES + 1)}}));
        let long = check_moments(&[Moment::default(), long]).unwrap_err();
        assert_eq!(long.code, Code::TooLarge);
        assert!(
            long.message.starts_with("moments[1].state.words: "),
            "{}",
            long.message
        );
    }

    #[test]
    fn moments_are_checked_against_the_board_each_problem_at_its_place() {
        let clocks: Clocks = serde_json::from_value(json!({"song": {"tempo": 90}})).unwrap();
        let declared: State = serde_json::from_value(json!({"bar": 0, "key": "Am"})).unwrap();
        let values: State = serde_json::from_value(json!({"bar": 3, "key": "Dm"})).unwrap();
        let board = id("song");
        let check =
            |moments: &[Moment]| check_moments_on(moments, &board, &clocks, &declared, &values);

        assert_eq!(
            check(&[
                moment(json!({"clocks": {"song": 8}, "state": {"bar": 2, "key": "C"}})),
                Moment::default()
            ]),
            Ok(())
        );

        let clock =
            check(&[Moment::default(), moment(json!({"clocks": {"talk": 8}}))]).unwrap_err();
        assert_eq!(clock.code, Code::NoSuchClock);
        assert!(
            clock.message.starts_with("moments[1].clocks.talk: "),
            "{}",
            clock.message
        );

        let name = check(&[moment(json!({"state": {"tempo": 90}}))]).unwrap_err();
        assert_eq!(name.code, Code::NoSuchState);
        assert!(
            name.message.starts_with("moments[0].state.tempo: "),
            "{}",
            name.message
        );
        assert!(
            name.message.contains("board `song` declares no `tempo`"),
            "{}",
            name.message
        );

        let typed = check(&[moment(json!({"state": {"bar": "two"}}))]).unwrap_err();
        assert_eq!(typed.code, Code::BadRequest);
        assert_eq!(
            typed.message,
            "moments[0].state.bar: `bar` is a number, and this value is text"
        );

        // The board's values with the moment's in place keep the board's cap on text.
        let half = "h".repeat(crate::MAX_STATE_TEXT_BYTES);
        let mut many = State::new();
        let mut wide = State::new();
        for index in 0..crate::MAX_STATE_BYTES / crate::MAX_STATE_TEXT_BYTES {
            many.insert(id(&format!("t{index}")), StateValue::Text(String::new()));
            wide.insert(id(&format!("t{index}")), StateValue::Text(half.clone()));
        }
        let mut one_more = wide.clone();
        one_more.insert(id("key"), StateValue::Text("x".into()));
        many.insert(id("key"), StateValue::Text(String::new()));
        let full = check_moments_on(
            &[Moment {
                clocks: BTreeMap::new(),
                state: wide.clone(),
            }],
            &board,
            &clocks,
            &many,
            &many,
        );
        assert_eq!(full, Ok(()));
        let over = check_moments_on(
            &[Moment {
                clocks: BTreeMap::new(),
                state: one_more,
            }],
            &board,
            &clocks,
            &many,
            &many,
        )
        .unwrap_err();
        assert_eq!(over.code, Code::TooLarge);
        assert!(
            over.message.starts_with("moments[0].state: "),
            "{}",
            over.message
        );
    }
}
