//! The stand-in: input that a canvas started for tests takes in place of the person's, so that a test presses, drags
//! and types through a board's controls, clicks a styled text's links, scrolls its scrolling regions, writes notes,
//! rates the board, sends lines in a feed's field, allows sound on the board and hands a content over, as the person
//! would (`stand_in`).
//! A canvas with a window refuses it, as the person's input is the person's.

use serde::{Deserialize, Serialize};

use crate::{ContentHash, HandedWhat, Id};

/// One step of the stand-in's input, as `stand_in` carries it: an object of one key that names it, `click`, `drag`,
/// `type`, `key`, `scroll`, `note`, `rate`, `chat`, `allow` or `hand`, with what that step takes beside it; a `click` with
/// `link` clicks a link of a styled text. A spot of a control is two fractions of its width and height, from its top left corner,
/// each from 0 to 1; of an image with a `do`, of the image as it is drawn, without its title and caption, so that a
/// click aims at a pixel, which the `send` it records carries. A note's spot is one of an image as it is drawn too,
/// with a `do` or without.
///
/// ```json
/// {"click": "start"}
/// {"click": "tempo", "at": [0.25, 0.5]}
/// {"click": "intro", "link": "open"}
/// {"drag": "bars", "from": [0.5, 0.5], "to": [0.9, 0.5]}
/// {"drag": "view", "from": [0.5, 0.5], "to": [0.6, 0.5], "shift": true}
/// {"type": "a note"}
/// {"key": "Enter", "ctrl": true}
/// {"scroll": "feed", "by": [0, 400]}
/// {"scroll": "view", "by": [0, 200], "ctrl": true}
/// {"note": "Less shine here.", "on": "photo", "at": [0.25, 0.5]}
/// {"rate": "helpful"}
/// {"chat": "chat", "text": "Yes, go ahead."}
/// {"allow": "sound"}
/// {"hand": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "what": "file", "name": "riff.ogg", "on": "song"}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "StepWire", into = "StepWire")]
pub enum Step {
    /// A press and a release of the primary button at a spot of the item's control, `at`, or at its centre. On a scene
    /// with a `do` (canvas #23), a spot of its view, whose click picks the point of the scene there.
    Click {
        /// The item.
        item: Id,
        /// The spot; the centre when not given.
        at: Option<[f64; 2]>,
    },
    /// A press and a release of the primary button on a link of a styled text, as the person clicks it: at the middle
    /// of the first character, in sight, of the spans that name the link, which runs the link's actions in place of
    /// the item's `do`. `{"click": "<item>", "link": "<name>"}` on the wire. Since 0.1.0.
    Link {
        /// The styled text's item.
        item: Id,
        /// The link's name, one of the item's `links` that a span names.
        link: Id,
    },
    /// A press at a spot of the item's control, a move to another with the button held, and a release there. On a
    /// scene (canvas #22) it turns the camera as the person's drag does: it orbits, or with `shift` it pans; one
    /// without `shift` that starts on a node with `drag`, or on what it holds, moves the node instead, writing the
    /// values of its `move` as the person's does (canvas #56).
    Drag {
        /// The item.
        item: Id,
        /// Where the press is.
        from: [f64; 2],
        /// Where the release is.
        to: [f64; 2],
        /// Whether Shift is held, which pans a scene's camera rather than orbiting it. Since 0.1.0.
        shift: bool,
    },
    /// Text typed into what has the keyboard focus, as a field has it after a click into it.
    Type {
        /// The text.
        text: String,
    },
    /// A key pressed and let go, with Ctrl or Shift held when they say so. Or, with `hold` (canvas #97), pressed and
    /// kept down, or let go: a key the stand-in holds stays down on its page of the board, where a `held` of the board
    /// reads it, through the steps after it and after the call, until a step lets it go.
    Key {
        /// The key's name, as egui names a key: such as `Enter`, `Tab`, `Backspace` or `ArrowLeft`.
        key: String,
        /// Whether Ctrl is held.
        ctrl: bool,
        /// Whether Shift is held.
        shift: bool,
        /// Since 0.1.0 (canvas #97): `true` presses the key and keeps it down, and `false` lets go of a key kept
        /// down; without it the key is pressed and let go. Neither takes `ctrl` nor `shift`.
        hold: Option<bool>,
    },
    /// The mouse wheel turned with the pointer over the item, at the centre of the part of it in sight, which moves
    /// the scrolling region under the pointer by `by` points, as far as it goes. Over a scene (canvas #22) it zooms the
    /// camera instead once a step pressed on the scene, until the pointer leaves it, as the person's wheel does; with
    /// `ctrl` it always zooms a scene, and scrolls nothing.
    Scroll {
        /// The item, of any kind.
        item: Id,
        /// How far the region's content moves, `[dx, dy]` in points: a positive `dy` brings what is further down into
        /// sight. Every scrolling region scrolls up and down only, so `dx` moves nothing yet: it is kept for regions
        /// that scroll sideways. Each at most [`Step::MOST_SCROLL`] either way. A positive `dy`, the wheel turned
        /// toward the person, takes a scene's camera farther away.
        by: [f64; 2],
        /// Whether Ctrl is held, which zooms a scene under the pointer. Since 0.1.0.
        ctrl: bool,
    },
    /// A note written as the person writes one in the window's panel of notes, by the stand-in: on the board, on the
    /// item `on`, at the pixel of the image `on` that the spot `at` falls on, once its picture is there, on the image
    /// while it is not; or, since 0.1.0 (canvas #23), at the point of the scene of the 3D view `on` that the ray
    /// through the spot `at` of the view hits, in the space of the innermost node with an id round the surface hit,
    /// with that node, as the panel's pick of a spot puts it, on the view while the ray hits nothing. A view whose
    /// stage is not ready to pick yet is refused, as a click on it is. It is a note by `stand_in`, and a `note` event as
    /// the person's is.
    Note {
        /// What the note says: from 1 to [`MAX_NOTE_BYTES`](crate::MAX_NOTE_BYTES) bytes, not blank.
        text: String,
        /// The item it is on; on the board when not given.
        on: Option<Id>,
        /// With `on`, an image or a 3D view: the spot, two fractions of the image's or the view's width and height as
        /// it is drawn, from its top left corner, each from 0 to 1, which names a pixel of an image as a click's `at`
        /// does, and a point of a scene as a click's on a view does.
        at: Option<[f64; 2]>,
    },
    /// The board rated as the person rates it with the pair in the window's tab bar, by the stand-in: `helpful` or
    /// `not_helpful`, at the board's latest revision. The same pick as the last one at that revision records nothing;
    /// any other records a `rating` event by `stand_in`, as a press of the pair records one by the person.
    Rate {
        /// Whether it is `helpful`; `not_helpful` when not.
        helpful: bool,
    },
    /// A line written in a feed's field and sent, as the person sends one (canvas #45): a click into the field of the
    /// feed `item`, a feed with `chat`, the words typed at its end, and Enter, through the page's input. It is an
    /// entry by the stand-in, and a `chat` event by `stand_in`, as the person's is by the person; a blank line is not
    /// sent, as the field sends none. `{"chat": "<item>", "text": "<words>"}` on the wire. Since 0.1.0.
    Chat {
        /// The feed.
        item: Id,
        /// The words: at most [`MAX_CHAT_LINE_BYTES`](crate::MAX_CHAT_LINE_BYTES) bytes, which is what the field takes.
        text: String,
    },
    /// A press of the board's "Allow sound here", as the person presses it (canvas #30): the button under the board's
    /// title that shows once a sound was refused on it, which allows sound on the board until the canvas ends.
    /// `{"allow": "sound"}` on the wire, the only thing it allows yet. Since 0.1.0.
    AllowSound,
    /// A content handed over as the person hands one over (canvas #81), by the stand-in: one the store holds already,
    /// as a `content_put` kept it, named by its hash, so that the canvas reads no file a request names. It is a
    /// `handed` event by `stand_in`, as the person's is by the person: a text and an image as a `paste`, a file as a
    /// `drop`. A content the store lacks is refused. `{"hand": "<hash>", "what": "image"}` on the wire. Since 0.1.0.
    Hand {
        /// The content's hash.
        hash: ContentHash,
        /// What it is handed over as.
        what: HandedWhat,
        /// With `file`: the file's name, without a directory, from 1 to [`Step::MOST_NAME`] bytes.
        name: Option<String>,
        /// The item the pointer is over; none beside every item.
        on: Option<Id>,
    },
}

impl Step {
    /// The most steps one `stand_in` carries.
    pub const MOST_IN_A_CALL: usize = 100;

    /// The most points a `scroll` step moves its region either way on each axis.
    pub const MOST_SCROLL: f64 = 100_000.0;

    /// The keys a step may give, as its wire form reads them: the one that names it, and what it takes beside it.
    pub const KEYS: [&'static str; 22] = [
        "click", "at", "link", "drag", "from", "to", "type", "key", "ctrl", "shift", "hold",
        "scroll", "by", "note", "on", "rate", "chat", "text", "allow", "hand", "what", "name",
    ];

    /// The most bytes the `name` of a `hand` step holds: as long as a file's name is on the person's disk.
    pub const MOST_NAME: usize = 255;

    /// The item it aims at, for a click, a drag, a scroll or a chat line, or a note on an item.
    pub fn item(&self) -> Option<&Id> {
        match self {
            Self::Click { item, .. }
            | Self::Link { item, .. }
            | Self::Drag { item, .. }
            | Self::Scroll { item, .. }
            | Self::Chat { item, .. } => Some(item),
            Self::Note { on, .. } | Self::Hand { on, .. } => on.as_ref(),
            Self::Type { .. } | Self::Key { .. } | Self::Rate { .. } | Self::AllowSound => None,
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
    link: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    drag: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<[f64; 2]>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    typed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    ctrl: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    shift: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hold: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hand: Option<ContentHash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    what: Option<HandedWhat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Whether a spot is two fractions from 0 to 1, of the width and height of `of`.
fn spot(name: &str, of: &str, at: [f64; 2]) -> Result<[f64; 2], String> {
    if at.iter().all(|fraction| (0.0..=1.0).contains(fraction)) {
        Ok(at)
    } else {
        Err(format!(
            "a step's `{name}` is two fractions of {of}'s width and height, each from 0 to 1, not {at:?}"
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
            ("type", wire.typed.is_some()),
            ("key", wire.key.is_some()),
            ("scroll", wire.scroll.is_some()),
            ("note", wire.note.is_some()),
            ("rate", wire.rate.is_some()),
            ("chat", wire.chat.is_some()),
            ("allow", wire.allow.is_some()),
            ("hand", wire.hand.is_some()),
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
                "a step gives one of `click`, `drag`, `type`, `key`, `scroll`, `note`, `rate`, `chat`, `allow` \
                 and `hand`, and this one gives {has}"
            ));
        };
        let besides: &[&str] = match *name {
            "click" => &["at", "link"],
            "drag" => &["from", "to", "shift"],
            "key" => &["ctrl", "shift", "hold"],
            "scroll" => &["by", "ctrl"],
            "note" => &["on", "at"],
            "chat" => &["text"],
            "hand" => &["what", "name", "on"],
            _ => &[],
        };
        let others = [
            ("at", wire.at.is_some()),
            ("link", wire.link.is_some()),
            ("from", wire.from.is_some()),
            ("to", wire.to.is_some()),
            ("ctrl", wire.ctrl),
            ("shift", wire.shift),
            ("hold", wire.hold.is_some()),
            ("by", wire.by.is_some()),
            ("on", wire.on.is_some()),
            ("text", wire.text.is_some()),
            ("what", wire.what.is_some()),
            ("name", wire.name.is_some()),
        ];
        if let Some((other, _)) = others
            .iter()
            .find(|(other, here)| *here && !besides.contains(other))
        {
            let article = if *name == "allow" { "an" } else { "a" };
            return Err(format!("{article} `{name}` step has no `{other}`"));
        }
        if let Some(rating) = wire.rate {
            return match rating.as_str() {
                "helpful" => Ok(Self::Rate { helpful: true }),
                "not_helpful" => Ok(Self::Rate { helpful: false }),
                _ => Err(
                    "a `rate` step rates the board `helpful` or `not_helpful`, and gives neither"
                        .into(),
                ),
            };
        }
        if let Some(what) = wire.allow {
            return match what.as_str() {
                "sound" => Ok(Self::AllowSound),
                _ => Err(format!(
                    "an `allow` step allows `sound`, the only thing a board asks the person to allow, and not \
                     `{what}`"
                )),
            };
        }
        if let Some(hash) = wire.hand {
            let what = wire.what.ok_or(
                "a `hand` step needs `what`, what the content is handed over as: `text`, `image` or `file`",
            )?;
            match (what, &wire.name) {
                (HandedWhat::File, None) => {
                    return Err("a `hand` step of a `file` needs `name`, the file's name".into());
                }
                (HandedWhat::File, Some(name)) => {
                    if name.is_empty() || name.len() > Self::MOST_NAME || name.contains(['/', '\0'])
                    {
                        return Err(format!(
                            "a `hand` step's `name` is a file's name without a directory, from 1 to {} bytes",
                            Self::MOST_NAME
                        ));
                    }
                }
                (HandedWhat::Text | HandedWhat::Image, Some(_)) => {
                    return Err(
                        "a `hand` step has a `name` for a `file` alone, as a text and an image come from the \
                         clipboard without one"
                            .into(),
                    );
                }
                (HandedWhat::Text | HandedWhat::Image, None) => {}
            }
            return Ok(Self::Hand {
                hash,
                what,
                name: wire.name,
                on: wire.on,
            });
        }
        if let Some(item) = wire.chat {
            return Ok(Self::Chat {
                item,
                text: wire
                    .text
                    .ok_or("a `chat` step needs `text`, the words it sends")?,
            });
        }
        if let Some(item) = wire.scroll {
            return Ok(Self::Scroll {
                item,
                by: scrolled(wire.by.ok_or("a `scroll` step needs `by`")?)?,
                ctrl: wire.ctrl,
            });
        }
        if let Some(text) = wire.note {
            if wire.at.is_some() && wire.on.is_none() {
                return Err(
                    "a `note` step's `at` is a spot of the image or the 3D view `on` names, and it names none"
                        .into(),
                );
            }
            return Ok(Self::Note {
                text,
                on: wire.on,
                at: wire
                    .at
                    .map(|at| spot("at", "the image's or the 3D view", at))
                    .transpose()?,
            });
        }
        if let Some(link) = wire.link {
            if wire.at.is_some() {
                return Err(
                    "a `click` step with `link` clicks the link where a span names it, and has no `at`".into(),
                );
            }
            // `besides` let `link` through only beside `click`.
            let item = wire.click.ok_or("a `link` is a `click` step's")?;
            return Ok(Self::Link { item, link });
        }
        Ok(match (wire.click, wire.drag, wire.typed, wire.key) {
            (Some(item), ..) => Self::Click {
                item,
                at: wire
                    .at
                    .map(|at| spot("at", "the control", at))
                    .transpose()?,
            },
            (_, Some(item), ..) => Self::Drag {
                item,
                from: spot(
                    "from",
                    "the control",
                    wire.from.ok_or("a `drag` step needs `from`")?,
                )?,
                to: spot(
                    "to",
                    "the control",
                    wire.to.ok_or("a `drag` step needs `to`")?,
                )?,
                shift: wire.shift,
            },
            (_, _, Some(text), _) => Self::Type { text },
            (_, _, _, Some(key)) => {
                if wire.hold.is_some() && (wire.ctrl || wire.shift) {
                    return Err(
                        "a `key` step with `hold` has neither `ctrl` nor `shift`: a key is held with Shift down or \
                         not, and never while Ctrl is"
                            .into(),
                    );
                }
                Self::Key {
                    key,
                    ctrl: wire.ctrl,
                    shift: wire.shift,
                    hold: wire.hold,
                }
            }
            (None, None, None, None) => {
                return Err(
                    "a step gives one of `click`, `drag`, `type`, `key`, `scroll`, `note`, `rate`, `chat`, \
                     `allow` and `hand`"
                        .into(),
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
            link: None,
            drag: None,
            from: None,
            to: None,
            typed: None,
            key: None,
            ctrl: false,
            shift: false,
            hold: None,
            scroll: None,
            by: None,
            note: None,
            on: None,
            rate: None,
            chat: None,
            text: None,
            allow: None,
            hand: None,
            what: None,
            name: None,
        };
        match step {
            Step::Click { item, at } => {
                wire.click = Some(item);
                wire.at = at;
            }
            Step::Link { item, link } => {
                wire.click = Some(item);
                wire.link = Some(link);
            }
            Step::Drag {
                item,
                from,
                to,
                shift,
            } => {
                wire.drag = Some(item);
                wire.from = Some(from);
                wire.to = Some(to);
                wire.shift = shift;
            }
            Step::Type { text } => wire.typed = Some(text),
            Step::Key {
                key,
                ctrl,
                shift,
                hold,
            } => {
                wire.key = Some(key);
                wire.ctrl = ctrl;
                wire.shift = shift;
                wire.hold = hold;
            }
            Step::Scroll { item, by, ctrl } => {
                wire.scroll = Some(item);
                wire.by = Some(by);
                wire.ctrl = ctrl;
            }
            Step::Note { text, on, at } => {
                wire.note = Some(text);
                wire.on = on;
                wire.at = at;
            }
            Step::Rate { helpful } => {
                wire.rate = Some(if helpful { "helpful" } else { "not_helpful" }.to_owned());
            }
            Step::Chat { item, text } => {
                wire.chat = Some(item);
                wire.text = Some(text);
            }
            Step::AllowSound => wire.allow = Some("sound".to_owned()),
            Step::Hand {
                hash,
                what,
                name,
                on,
            } => {
                wire.hand = Some(hash);
                wire.what = Some(what);
                wire.name = name;
                wire.on = on;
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
                Step::Link {
                    item: id("intro"),
                    link: id("open"),
                },
                json!({"click": "intro", "link": "open"}),
            ),
            (
                Step::Drag {
                    item: id("bars"),
                    from: [0.5, 0.5],
                    to: [1.0, 0.0],
                    shift: false,
                },
                json!({"drag": "bars", "from": [0.5, 0.5], "to": [1.0, 0.0]}),
            ),
            (
                Step::Drag {
                    item: id("view"),
                    from: [0.5, 0.5],
                    to: [0.6, 0.5],
                    shift: true,
                },
                json!({"drag": "view", "from": [0.5, 0.5], "to": [0.6, 0.5], "shift": true}),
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
                    hold: None,
                },
                json!({"key": "Enter", "ctrl": true}),
            ),
            (
                Step::Key {
                    key: "W".into(),
                    ctrl: false,
                    shift: false,
                    hold: Some(true),
                },
                json!({"key": "W", "hold": true}),
            ),
            (
                Step::Key {
                    key: "W".into(),
                    ctrl: false,
                    shift: false,
                    hold: Some(false),
                },
                json!({"key": "W", "hold": false}),
            ),
            (
                Step::Scroll {
                    item: id("feed"),
                    by: [0.0, 400.0],
                    ctrl: false,
                },
                json!({"scroll": "feed", "by": [0.0, 400.0]}),
            ),
            (
                Step::Scroll {
                    item: id("view"),
                    by: [0.0, 200.0],
                    ctrl: true,
                },
                json!({"scroll": "view", "by": [0.0, 200.0], "ctrl": true}),
            ),
            (
                Step::Scroll {
                    item: id("wide"),
                    by: [-Step::MOST_SCROLL, 0.5],
                    ctrl: false,
                },
                json!({"scroll": "wide", "by": [-Step::MOST_SCROLL, 0.5]}),
            ),
            (
                Step::Note {
                    text: "On the board.".into(),
                    on: None,
                    at: None,
                },
                json!({"note": "On the board."}),
            ),
            (
                Step::Note {
                    text: "On the photo.".into(),
                    on: Some(id("photo")),
                    at: None,
                },
                json!({"note": "On the photo.", "on": "photo"}),
            ),
            (
                Step::Note {
                    text: "Here.".into(),
                    on: Some(id("photo")),
                    at: Some([0.25, 1.0]),
                },
                json!({"note": "Here.", "on": "photo", "at": [0.25, 1.0]}),
            ),
            (Step::Rate { helpful: true }, json!({"rate": "helpful"})),
            (
                Step::Chat {
                    item: id("chat"),
                    text: "Yes, go ahead.".into(),
                },
                json!({"chat": "chat", "text": "Yes, go ahead."}),
            ),
            (
                Step::Chat {
                    item: id("chat"),
                    text: "  ".into(),
                },
                json!({"chat": "chat", "text": "  "}),
            ),
            (
                Step::Rate { helpful: false },
                json!({"rate": "not_helpful"}),
            ),
            (Step::AllowSound, json!({"allow": "sound"})),
            (
                Step::Hand {
                    hash: ContentHash::of(b"a screenshot"),
                    what: HandedWhat::Image,
                    name: None,
                    on: None,
                },
                json!({"hand": ContentHash::of(b"a screenshot"), "what": "image"}),
            ),
            (
                Step::Hand {
                    hash: ContentHash::of(b"ogg"),
                    what: HandedWhat::File,
                    name: Some("riff.ogg".into()),
                    on: Some(id("song")),
                },
                json!({"hand": ContentHash::of(b"ogg"), "what": "file", "name": "riff.ogg", "on": "song"}),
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
        let note = |on: Option<Id>| Step::Note {
            text: "x".into(),
            on,
            at: None,
        };
        assert_eq!(note(None).item(), None);
        assert_eq!(note(Some(id("photo"))).item(), Some(&id("photo")));
        assert_eq!(Step::Rate { helpful: true }.item(), None);
        let link = Step::Link {
            item: id("intro"),
            link: id("open"),
        };
        assert_eq!(link.item(), Some(&id("intro")));
        let chat = Step::Chat {
            item: id("chat"),
            text: "x".into(),
        };
        assert_eq!(chat.item(), Some(&id("chat")));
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
            (
                json!({"drag": "a", "from": [0, 0], "to": [1, 1], "ctrl": true}),
                "a `drag` step has no `ctrl`",
            ),
            (
                json!({"scroll": "a", "by": [0, 1], "shift": true}),
                "a `scroll` step has no `shift`",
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
            (
                json!({"note": "x", "click": "a"}),
                "gives `click` and `note`",
            ),
            (json!({"type": "x", "note": "y"}), "gives `type` and `note`"),
            (
                json!({"note": "x", "at": [0.5, 0.5]}),
                "`at` is a spot of the image or the 3D view `on` names, and it names none",
            ),
            (
                json!({"note": "x", "on": "a", "at": [1.5, 0.5]}),
                "two fractions of the image's or the 3D view's width and height",
            ),
            (
                json!({"note": "x", "on": "a", "by": [0, 1]}),
                "a `note` step has no `by`",
            ),
            (
                json!({"note": "x", "on": "a", "to": [0, 1]}),
                "a `note` step has no `to`",
            ),
            (
                json!({"click": "a", "on": "b"}),
                "a `click` step has no `on`",
            ),
            (json!({"note": "x", "on": "a/b"}), "not '/'"),
            (json!({"note": 3}), "invalid type"),
            (json!({"note": "x", "on": "a", "at": [0.5]}), "array"),
            (
                json!({"rate": "good"}),
                "a `rate` step rates the board `helpful` or `not_helpful`, and gives neither",
            ),
            (json!({"rate": "Helpful"}), "gives neither"),
            (json!({"rate": true}), "invalid type: boolean `true`"),
            (json!({"rate": null}), "gives none"),
            (
                json!({"rate": "helpful", "on": "a"}),
                "a `rate` step has no `on`",
            ),
            (
                json!({"rate": "helpful", "at": [0.5, 0.5]}),
                "a `rate` step has no `at`",
            ),
            (
                json!({"rate": "not_helpful", "click": "a"}),
                "gives `click` and `rate`",
            ),
            (
                json!({"rate": "helpful", "helpful": true}),
                "unknown field `helpful`",
            ),
            (
                json!({"click": "a", "link": "open", "at": [0.5, 0.5]}),
                "a `click` step with `link` clicks the link where a span names it, and has no `at`",
            ),
            (json!({"link": "open"}), "gives none"),
            (
                json!({"drag": "a", "from": [0, 0], "to": [1, 1], "link": "open"}),
                "a `drag` step has no `link`",
            ),
            (
                json!({"note": "x", "on": "a", "link": "open"}),
                "a `note` step has no `link`",
            ),
            (json!({"click": "a", "link": "a b"}), "not ' '"),
            (
                json!({"chat": "chat"}),
                "a `chat` step needs `text`, the words it sends",
            ),
            (json!({"text": "hi"}), "gives none"),
            (
                json!({"type": "x", "text": "hi"}),
                "a `type` step has no `text`",
            ),
            (
                json!({"chat": "chat", "text": "hi", "at": [0.5, 0.5]}),
                "a `chat` step has no `at`",
            ),
            (
                json!({"chat": "chat", "type": "hi"}),
                "gives `type` and `chat`",
            ),
            (json!({"chat": "a b", "text": "hi"}), "not ' '"),
            (
                json!({"allow": "camera"}),
                "an `allow` step allows `sound`, the only thing a board asks the person to allow, and not `camera`",
            ),
            (
                json!({"allow": "sound", "at": [0.5, 0.5]}),
                "an `allow` step has no `at`",
            ),
            (
                json!({"allow": "sound", "rate": "helpful"}),
                "gives `rate` and `allow`",
            ),
            (json!({"chat": "chat", "text": 3}), "invalid type"),
            (
                json!({"hand": ContentHash::of(b"x")}),
                "a `hand` step needs `what`",
            ),
            (
                json!({"hand": ContentHash::of(b"x"), "what": "file"}),
                "a `hand` step of a `file` needs `name`",
            ),
            (
                json!({"hand": ContentHash::of(b"x"), "what": "file", "name": "a/b.png"}),
                "a file's name without a directory",
            ),
            (
                json!({"hand": ContentHash::of(b"x"), "what": "text", "name": "a.txt"}),
                "has a `name` for a `file` alone",
            ),
            (
                json!({"hand": ContentHash::of(b"x"), "what": "sound"}),
                "unknown variant",
            ),
            (json!({"hand": "abc", "what": "text"}), "digits"),
            (
                json!({"hand": ContentHash::of(b"x"), "what": "text", "at": [0.5, 0.5]}),
                "a `hand` step has no `at`",
            ),
            (
                json!({"click": "go", "what": "text"}),
                "a `click` step has no `what`",
            ),
        ] {
            let error = serde_json::from_value::<Step>(wrong.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{wrong}: {error}");
        }
    }
}
