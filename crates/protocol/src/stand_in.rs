//! The stand-in: input that a canvas started for tests takes in place of the person's, so that a test presses,
//! drags and types through a board's controls, and scrolls its scrolling regions, as the person would (`stand_in`).
//! A canvas with a window refuses it, as the person's input is the person's.

use serde::{Deserialize, Serialize};

use crate::Id;

/// One step of the stand-in's input, as `stand_in` carries it: an object of one key that names it, `click`, `drag`,
/// `type`, `key` or `scroll`, with what that step takes beside it. A spot of a control is two fractions of its width
/// and height, from its top left corner, each from 0 to 1; of an image with a `do`, of the image as it is drawn,
/// without its title and caption, so that a click aims at a pixel, which the `send` it records carries.
///
/// ```json
/// {"click": "start"}
/// {"click": "tempo", "at": [0.25, 0.5]}
/// {"drag": "bars", "from": [0.5, 0.5], "to": [0.9, 0.5]}
/// {"type": "a note"}
/// {"key": "Enter", "ctrl": true}
/// {"scroll": "feed", "by": [0, 400]}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "StepWire", into = "StepWire")]
pub enum Step {
    /// A press and a release of the primary button at a spot of the item's control, `at`, or at its centre.
    Click {
        /// The item.
        item: Id,
        /// The spot; the centre when not given.
        at: Option<[f64; 2]>,
    },
    /// A press at a spot of the item's control, a move to another with the button held, and a release there.
    Drag {
        /// The item.
        item: Id,
        /// Where the press is.
        from: [f64; 2],
        /// Where the release is.
        to: [f64; 2],
    },
    /// Text typed into what has the keyboard focus, as a field has it after a click into it.
    Type {
        /// The text.
        text: String,
    },
    /// A key pressed and let go, with Ctrl or Shift held when they say so.
    Key {
        /// The key's name, as egui names a key: such as `Enter`, `Tab`, `Backspace` or `ArrowLeft`.
        key: String,
        /// Whether Ctrl is held.
        ctrl: bool,
        /// Whether Shift is held.
        shift: bool,
    },
    /// The mouse wheel turned with the pointer over the item, at the centre of the part of it in sight, which moves
    /// the scrolling region under the pointer by `by` points, as far as it goes.
    Scroll {
        /// The item, of any kind.
        item: Id,
        /// How far the region's content moves, `[dx, dy]` in points: a positive `dy` brings what is further down into
        /// sight. Every scrolling region scrolls up and down only, so `dx` moves nothing yet: it is kept for regions
        /// that scroll sideways. Each at most [`Step::MOST_SCROLL`] either way.
        by: [f64; 2],
    },
}

impl Step {
    /// The most steps one `stand_in` carries.
    pub const MOST_IN_A_CALL: usize = 100;

    /// The most points a `scroll` step moves its region either way on each axis.
    pub const MOST_SCROLL: f64 = 100_000.0;

    /// The keys a step may give, as its wire form reads them: the one that names it, and what it takes beside it.
    pub const KEYS: [&'static str; 11] = [
        "click", "at", "drag", "from", "to", "type", "key", "ctrl", "shift", "scroll", "by",
    ];

    /// The item it aims at, for a click, a drag or a scroll.
    pub fn item(&self) -> Option<&Id> {
        match self {
            Self::Click { item, .. } | Self::Drag { item, .. } | Self::Scroll { item, .. } => {
                Some(item)
            }
            Self::Type { .. } | Self::Key { .. } => None,
        }
    }
}

/// A step as it is written: each key it may give.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    click: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    drag: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<[f64; 2]>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    ctrl: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    shift: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<[f64; 2]>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Whether a spot is two fractions from 0 to 1.
fn spot(name: &str, at: [f64; 2]) -> Result<[f64; 2], String> {
    if at.iter().all(|fraction| (0.0..=1.0).contains(fraction)) {
        Ok(at)
    } else {
        Err(format!(
            "a step's `{name}` is two fractions of the control's width and height, each from 0 to 1, not {at:?}"
        ))
    }
}

/// Whether a scroll's `by` is two numbers within [`Step::MOST_SCROLL`] either way.
fn scrolled(by: [f64; 2]) -> Result<[f64; 2], String> {
    if by.iter().all(|points| points.abs() <= Step::MOST_SCROLL) {
        Ok(by)
    } else {
        Err(format!(
            "a `scroll` step's `by` is two numbers of points, each from -{most} to {most}, not {by:?}",
            most = Step::MOST_SCROLL
        ))
    }
}

impl TryFrom<StepWire> for Step {
    type Error = String;

    fn try_from(wire: StepWire) -> Result<Self, String> {
        let given: Vec<&str> = [
            ("click", wire.click.is_some()),
            ("drag", wire.drag.is_some()),
            ("type", wire.text.is_some()),
            ("key", wire.key.is_some()),
            ("scroll", wire.scroll.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, here)| here.then_some(name))
        .collect();
        let [name] = given.as_slice() else {
            let has = if given.is_empty() {
                "none".to_owned()
            } else {
                given
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            };
            return Err(format!(
                "a step gives one of `click`, `drag`, `type`, `key` and `scroll`, and this one gives {has}"
            ));
        };
        let besides: &[&str] = match *name {
            "click" => &["at"],
            "drag" => &["from", "to"],
            "key" => &["ctrl", "shift"],
            "scroll" => &["by"],
            _ => &[],
        };
        let others = [
            ("at", wire.at.is_some()),
            ("from", wire.from.is_some()),
            ("to", wire.to.is_some()),
            ("ctrl", wire.ctrl),
            ("shift", wire.shift),
            ("by", wire.by.is_some()),
        ];
        if let Some((other, _)) = others
            .iter()
            .find(|(other, here)| *here && !besides.contains(other))
        {
            return Err(format!("a `{name}` step has no `{other}`"));
        }
        if let Some(item) = wire.scroll {
            return Ok(Self::Scroll {
                item,
                by: scrolled(wire.by.ok_or("a `scroll` step needs `by`")?)?,
            });
        }
        Ok(match (wire.click, wire.drag, wire.text, wire.key) {
            (Some(item), ..) => Self::Click {
                item,
                at: wire.at.map(|at| spot("at", at)).transpose()?,
            },
            (_, Some(item), ..) => Self::Drag {
                item,
                from: spot("from", wire.from.ok_or("a `drag` step needs `from`")?)?,
                to: spot("to", wire.to.ok_or("a `drag` step needs `to`")?)?,
            },
            (_, _, Some(text), _) => Self::Type { text },
            (_, _, _, Some(key)) => Self::Key {
                key,
                ctrl: wire.ctrl,
                shift: wire.shift,
            },
            (None, None, None, None) => {
                return Err(
                    "a step gives one of `click`, `drag`, `type`, `key` and `scroll`".into(),
                );
            }
        })
    }
}

impl From<Step> for StepWire {
    fn from(step: Step) -> Self {
        let mut wire = Self {
            click: None,
            at: None,
            drag: None,
            from: None,
            to: None,
            text: None,
            key: None,
            ctrl: false,
            shift: false,
            scroll: None,
            by: None,
        };
        match step {
            Step::Click { item, at } => {
                wire.click = Some(item);
                wire.at = at;
            }
            Step::Drag { item, from, to } => {
                wire.drag = Some(item);
                wire.from = Some(from);
                wire.to = Some(to);
            }
            Step::Type { text } => wire.text = Some(text),
            Step::Key { key, ctrl, shift } => {
                wire.key = Some(key);
                wire.ctrl = ctrl;
                wire.shift = shift;
            }
            Step::Scroll { item, by } => {
                wire.scroll = Some(item);
                wire.by = Some(by);
            }
        }
        wire
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn every_step_is_one_object_of_one_key_and_reads_back_the_same() {
        for (step, wire) in [
            (
                Step::Click {
                    item: id("go"),
                    at: None,
                },
                json!({"click": "go"}),
            ),
            (
                Step::Click {
                    item: id("tempo"),
                    at: Some([0.25, 0.5]),
                },
                json!({"click": "tempo", "at": [0.25, 0.5]}),
            ),
            (
                Step::Drag {
                    item: id("bars"),
                    from: [0.5, 0.5],
                    to: [1.0, 0.0],
                },
                json!({"drag": "bars", "from": [0.5, 0.5], "to": [1.0, 0.0]}),
            ),
            (
                Step::Type {
                    text: "a note".into(),
                },
                json!({"type": "a note"}),
            ),
            (
                Step::Key {
                    key: "Enter".into(),
                    ctrl: true,
                    shift: false,
                },
                json!({"key": "Enter", "ctrl": true}),
            ),
            (
                Step::Scroll {
                    item: id("feed"),
                    by: [0.0, 400.0],
                },
                json!({"scroll": "feed", "by": [0.0, 400.0]}),
            ),
            (
                Step::Scroll {
                    item: id("wide"),
                    by: [-Step::MOST_SCROLL, 0.5],
                },
                json!({"scroll": "wide", "by": [-Step::MOST_SCROLL, 0.5]}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&step).unwrap(), wire);
            assert_eq!(serde_json::from_value::<Step>(wire).unwrap(), step);
        }
        assert_eq!(
            Step::Type {
                text: String::new()
            }
            .item(),
            None
        );
    }

    #[test]
    fn a_step_that_does_not_read_says_why() {
        for (wrong, reason) in [
            (json!({}), "gives none"),
            (
                json!({"click": "a", "type": "x"}),
                "gives `click` and `type`",
            ),
            (
                json!({"click": "a", "to": [0, 0]}),
                "a `click` step has no `to`",
            ),
            (
                json!({"type": "x", "shift": true}),
                "a `type` step has no `shift`",
            ),
            (json!({"drag": "a", "from": [0, 0]}), "needs `to`"),
            (json!({"click": "a", "at": [0.5, 1.5]}), "each from 0 to 1"),
            (json!({"click": "a", "at": [0.5]}), "array"),
            (json!({"click": "a/b"}), "not '/'"),
            (json!({"press": "a"}), "press"),
            (json!({"scroll": "a"}), "a `scroll` step needs `by`"),
            (
                json!({"scroll": "a", "by": [0, 100_001]}),
                "each from -100000 to 100000",
            ),
            (
                json!({"scroll": "a", "by": [0, 1], "at": [0.5, 0.5]}),
                "a `scroll` step has no `at`",
            ),
            (
                json!({"click": "a", "by": [0, 1]}),
                "a `click` step has no `by`",
            ),
            (
                json!({"scroll": "a", "click": "b", "by": [0, 1]}),
                "gives `click` and `scroll`",
            ),
        ] {
            let error = serde_json::from_value::<Step>(wrong.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{wrong}: {error}");
        }
    }
}
