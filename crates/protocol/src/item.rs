//! Items: what a board shows, as an agent puts it and as the board holds it.

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, DeserializeSeed, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::action::check_actions;
use crate::control::{
    Button, ChoiceOption, ChoiceStyle, Control, Field, Number, Slider, Toggle, TransportControl,
    write_some_number,
};
use crate::draw::{self, Drawing, Shape, capped_shapes};
use crate::scene::{Ground, ModelFacts, Scene, SceneCamera, SceneNode};
use crate::sound::{Sound, SoundFormat, SoundSource, Synth, Tone};
use crate::span::{
    self, CodeLine, CodeMark, CodeView, Span, StoredStyled, WireLines, capped_marks, capped_spans,
    check_styled, wire_lines,
};
use crate::{
    Action, Bytes, Code, ContentHash, Failure, Feed, Id, Live, MAX_BOARD_MARKS, MAX_CONTENT_BYTES,
    MAX_LABEL_BYTES, MAX_LINKS, MAX_MARKS, MAX_PARTED_BYTES, MAX_TABLE_CELLS, MAX_TABLE_COLUMNS,
    Problem,
};

/// An item as an agent puts it on a board: `item_put`. A put on an id the board already has replaces that item in
/// place, where it stands in the layout and in the board's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// The item's id on its board.
    pub id: Id,
    /// A heading shown above the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A line shown below the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Whether the item is marked: drawn with a frame round what it draws, so that the person sees which one the
    /// agent means. False when not given, and written as none; a live `mark` decides it in its place ([`Live::mark`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mark: bool,
    /// Regions of an image that the agent marks, in its pixels, each drawn over the image with its words ([`Mark`]):
    /// on an image only, at most [`MAX_MARKS`] ([`Item::check_marks`]); a code view's marks are in its content
    /// ([`CodeView::marks`]). None when not given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// What the item shows.
    pub content: Content,
    /// What the item does by itself, `do` on the wire: the actions a press of a button runs in place of its `press`
    /// event, those a field runs as the person presses the key that sends (Enter in a field of one line, Ctrl+Enter in
    /// one of several), and those a text, a Markdown, an image, a table, a styled text, a code view, a drawing or a 3D
    /// view runs as the person clicks it. None when not given; a toggle, a choice, a slider and a number take none
    /// ([`Item::check_do`]).
    #[serde(rename = "do", default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    /// A styled text's links, each a name with the actions a click on a span that names it runs, in place of the
    /// item's `do` ([`Links`]): on a styled text only, at most [`MAX_LINKS`] ([`Item::check_links`]). None when not
    /// given.
    #[serde(default, skip_serializing_if = "Links::is_empty")]
    pub links: Links,
    /// Its live properties, `live` on the wire: each property it gives as an expression the board's values decide as
    /// the board is drawn, in place of what the item says without it ([`Live`]). None when not given.
    #[serde(default, skip_serializing_if = "Live::is_empty")]
    pub live: Live,
}

impl Item {
    /// For a scene, its nodes and its camera, which tracks move (canvas #56); none for any other item.
    pub fn scene_of(&self) -> Option<crate::SceneOf<'_>> {
        match &self.content {
            Content::Scene(scene) => Some(crate::SceneOf {
                nodes: &scene.nodes,
                camera: scene.camera.as_ref(),
            }),
            _ => None,
        }
    }

    /// The lists of actions it holds beside its `do`: its links, and a scene's nodes' ([`Lists`]).
    pub fn lists(&self) -> Lists<'_> {
        Lists {
            links: &self.links,
            nodes: match &self.content {
                Content::Scene(scene) => &scene.nodes,
                _ => &[],
            },
        }
    }

    /// Whether its `live` keeps its own rules, whatever the board declares: each property one its kind has, and each
    /// expression within its caps ([`Live::check`]). Whether the board declares the values they name, of the types
    /// they need, the board checks ([`live_problems`](crate::live_problems)).
    pub fn check_live(&self) -> Result<(), Failure> {
        self.live.check(self.content.kind())
    }

    /// Whether its `do` keeps its rules, whatever the board declares: only a kind that takes one has it, a button,
    /// a field, a text, a Markdown, an image, a table, a styled text, a code view, a drawing or a 3D view
    /// ([`KINDS_WITH_DO`]); a button has
    /// `value`, `do` or both; and the list holds at
    /// most [`MAX_ACTIONS`](crate::MAX_ACTIONS) actions, each as [`Action::check`] checks it. Whether the board
    /// declares the values its actions name, the board checks ([`action_problems`](crate::action_problems)).
    pub fn check_do(&self) -> Result<(), Failure> {
        check_do(self.content.kind(), &self.content, &self.actions)
    }

    /// Whether its `links` keep their rules, whatever the board declares, after its `do`: only a styled text has them,
    /// at most [`MAX_LINKS`], each name given once and each list as a `do`'s ([`check_actions`]); and whether each
    /// span of a styled text it carries names a link it has ([`check_span_links`](crate::check_span_links)). A
    /// content named by its hash the canvas checks so, as it reads it from its store. Whether the board declares the
    /// values the actions name, the board checks ([`action_problems`](crate::action_problems)).
    pub fn check_links(&self) -> Result<(), Failure> {
        self.links.check(self.content.kind())?;
        if let Content::Styled { spans } = &self.content {
            span::check_span_links(spans, &self.links)?;
        }
        Ok(())
    }

    /// Whether its `marks` keep their rules, after its `live`: only an image has them ([`check_marks_kind`]), at
    /// most [`MAX_MARKS`] of them, each as [`Mark::check`] checks it ([`check_marks`]).
    pub fn check_marks(&self) -> Result<(), Failure> {
        check_marks_kind(self.content.kind(), &self.marks)?;
        check_marks(&self.marks)
    }

    /// Whether its words keep to [`MAX_LABEL_BYTES`]: its title, its caption, an image's `alt`, and a control's
    /// words ([`Control::check_labels`]). Its marks' words [`Item::check_marks`] checks.
    pub fn check_labels(&self) -> Result<(), Failure> {
        let alt = match &self.content {
            Content::Image { alt, .. } | Content::Stored { alt, .. } => alt.as_deref(),
            _ => None,
        };
        for (what, label) in [
            ("title", self.title.as_deref()),
            ("caption", self.caption.as_deref()),
            ("alt", alt),
        ] {
            if let Some(label) = label {
                check_label(what, label)?;
            }
        }
        if let Content::Control(control) = &self.content {
            control.check_labels()?;
        }
        if let Content::Sound(Sound {
            label: Some(label), ..
        }) = &self.content
        {
            check_label("label", label)?;
        }
        Ok(())
    }
}

/// The kinds whose item takes a `do`: those the person presses, clicks or sends from; a 3D view since canvas #23, whose
/// click picks a point of its scene. A toggle, a choice, a slider and a number change a value, which a `when` follows
/// in their place.
pub const KINDS_WITH_DO: [&str; 10] = [
    "button", "field", "text", "markdown", "image", "table", "styled", "code", "draw", "scene",
];

/// Whether an item of `kind`, showing `content`, can have `actions` as its `do` ([`Item::check_do`]).
fn check_do(kind: &str, content: &Content, actions: &[Action]) -> Result<(), Failure> {
    if let Content::Control(Control::Button(Button { value: None, .. })) = content
        && actions.is_empty()
    {
        return Err(Failure::new(
            Code::BadContent,
            "a button needs `value`, the number its presses count, or the item's `do`, the actions a press runs",
            "give the button a `value` the board's `state` declares, or give its item a `do`",
        ));
    }
    if actions.is_empty() {
        return Ok(());
    }
    if matches!(content, Content::Feed(_)) {
        return Err(Failure::new(
            Code::BadContent,
            "a feed takes no `do`: the person's lines in its field come to the session as `chat` events",
            "leave `do` out of the feed's item, and read the person's lines with `canvas events`",
        ));
    }
    if matches!(content, Content::Sound(_)) {
        return Err(Failure::new(
            Code::BadContent,
            "a sound takes no `do`: its button plays it and stops it",
            "leave `do` out of the sound's item; to do more as it plays, give the document a `when` that follows \
             {\"sounding\": \"<item>\"} through a value, or a button whose `do` plays it with a `sound` action",
        ));
    }
    if !KINDS_WITH_DO.contains(&kind) {
        let follows = match content {
            Content::Control(control) => control.shows().map_or_else(
                || "the value it changes".to_owned(),
                |shows| format!("`{}`", shows.name),
            ),
            _ => "the value it changes".to_owned(),
        };
        return Err(Failure::new(
            Code::BadContent,
            format!("a {kind} takes no `do`: a `when` on the value it changes does what one would"),
            format!(
                "leave `do` out of the item, and give the document a `when` that follows {follows}: \
                 {{\"changes\": \"<name>\", \"do\": [...]}}"
            ),
        ));
    }
    check_actions("do", actions)
}

/// A styled text's links, `links` beside its item's `do`: each a name, an id, with the list of actions a click on a
/// span that names it runs, in place of the item's `do`. On the wire an object, in its order: `{"<name>": [<action>,
/// ...], ...}`. It is read with every name as written, one given twice twice, so that the check tells it
/// ([`Links::check`]).
///
/// ```json
/// {"links": {"open": [{"send": "open"}], "next": [{"step": "page"}]}}
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Links(pub Vec<(Id, Vec<Action>)>);

impl Links {
    /// Whether it has no link.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The actions of the link named `name`; none when it has no such link.
    pub fn get(&self, name: &str) -> Option<&[Action]> {
        self.0
            .iter()
            .find(|(link, _)| link.as_str() == name)
            .map(|(_, actions)| actions.as_slice())
    }

    /// Whether it has a link named `name`.
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Whether the links of an item of `kind` keep their rules, whatever the board declares: none on a kind other
    /// than a styled text, [`Code::BadContent`]; at most [`MAX_LINKS`], [`Code::TooLarge`]; each name given once,
    /// [`Code::BadContent`]; and each list of actions as a `do`'s ([`check_actions`]), at `links.<name>`.
    pub fn check(&self, kind: &str) -> Result<(), Failure> {
        if self.is_empty() {
            return Ok(());
        }
        if kind != "styled" {
            return Err(Failure::new(
                Code::BadContent,
                format!("a {kind} takes no `links`: only a styled text's spans name links"),
                "leave `links` out of the item, or give it a `do`, which runs as the person clicks it; a styled \
                 text's span names one of its item's links with `link`",
            ));
        }
        if self.0.len() > MAX_LINKS {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the item has {} links, past the {MAX_LINKS} an item has",
                    self.0.len()
                ),
                "give the item fewer links: spans may name one link, and a link's `send` carries its name",
            ));
        }
        for (index, (name, actions)) in self.0.iter().enumerate() {
            if self.0[..index].iter().any(|(before, _)| before == name) {
                return Err(Failure::new(
                    Code::BadContent,
                    format!("the link `{name}` is given twice in `links`"),
                    "give each link once, with every action it runs in its one list",
                ));
            }
            check_actions(&format!("links.{name}"), actions)?;
        }
        Ok(())
    }
}

/// The lists of actions an item holds beside its `do`, each with its place in the item, as the board's checks read
/// them: a styled text's links, at `links.<name>`, up to [`MAX_LINKS`], past which they are a problem of their own and
/// are not read; and since canvas #56 each `do` of a scene's nodes, at `content.nodes[3].do`, and the clock each of its
/// model nodes' animations plays on, at `content.nodes[3].animation.clock` ([`Item::lists`], [`HeldItem::lists`]).
/// Read from a link's list alone, it has no nodes.
#[derive(Debug, Clone, Copy)]
pub struct Lists<'a> {
    /// The item's links.
    pub links: &'a Links,
    /// A scene's nodes; none for any other item.
    pub nodes: &'a [SceneNode],
}

impl<'a> From<&'a Links> for Lists<'a> {
    fn from(links: &'a Links) -> Self {
        Self { links, nodes: &[] }
    }
}

impl<'a> Lists<'a> {
    /// Each list, with its place in the item: the links' first, then the nodes', in the order
    /// [`crate::scene::node_places`] gives them.
    pub fn each(&self) -> Vec<(String, &'a [Action])> {
        let mut found: Vec<(String, &'a [Action])> = Vec::new();
        if self.links.0.len() <= MAX_LINKS {
            found.extend(
                self.links
                    .0
                    .iter()
                    .map(|(name, actions)| (format!("links.{name}"), actions.as_slice())),
            );
        }
        found.extend(
            crate::scene::node_places(self.nodes)
                .into_iter()
                .filter(|(_, node)| !node.actions.is_empty())
                .map(|(place, node)| (format!("{place}.do"), node.actions.as_slice())),
        );
        found
    }

    /// The clocks a scene's model nodes play their animations on, each with the place of its field in the item.
    pub fn clocks(&self) -> Vec<(String, &'a Id)> {
        crate::scene::node_places(self.nodes)
            .into_iter()
            .filter_map(|(place, node)| {
                let animation = node.animation.as_ref()?;
                Some((format!("{place}.animation.clock"), &animation.clock))
            })
            .collect()
    }
}

impl Serialize for Links {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap as _;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, actions) in &self.0 {
            map.serialize_entry(name, actions)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Links {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LinksVisitor;

        impl<'de> Visitor<'de> for LinksVisitor {
            type Value = Links;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of links, each an id with the list of actions it runs")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Links, A::Error> {
                let mut links = Vec::new();
                while let Some(name) = map.next_key::<Id>()? {
                    links.push((name, map.next_value::<Vec<Action>>()?));
                }
                Ok(Links(links))
            }
        }

        deserializer.deserialize_map(LinksVisitor)
    }
}

/// Whether a title, a caption or an image's words, which `what` names, keep to [`MAX_LABEL_BYTES`].
pub fn check_label(what: &str, label: &str) -> Result<(), Failure> {
    if label.len() <= MAX_LABEL_BYTES {
        return Ok(());
    }
    Err(Failure::new(
        Code::TooLarge,
        format!(
            "the {what} holds {} bytes, past the cap of {MAX_LABEL_BYTES}",
            label.len()
        ),
        format!(
            "keep the {what} to words read at a glance, and put longer text in an item of its own"
        ),
    ))
}

/// A region of an image that an agent marks, one of an image item's `marks`, in the stored image's own pixels from
/// its top left: a rectangle, or, without `size`, a ring round the point `at`. The canvas draws it over the image as
/// the image is scaled, cut at the image's edges, with its words beside it.
///
/// ```json
/// {"at": [120, 80], "size": [64, 48], "label": "the crack"}
/// {"at": [410, 96]}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// The rectangle's top left corner, or the ring's centre: `[x, y]` in pixels from the image's top left, each at
    /// least 0. One past the image's edge marks what of the region is on it, which may be nothing.
    pub at: [f64; 2],
    /// The rectangle's width and height in pixels, each above 0; none for a ring round `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 2]>,
    /// The words drawn beside it, at most [`MAX_LABEL_BYTES`]; none when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Mark {
    /// Whether it keeps its rules: `at` two numbers of at least 0 and `size` two numbers above 0, each
    /// [`Code::BadContent`] otherwise, and its words within [`MAX_LABEL_BYTES`] ([`check_label`]). `place` names it
    /// in the failure, as `marks[2]`.
    pub fn check(&self, place: &str) -> Result<(), Failure> {
        if !self
            .at
            .iter()
            .all(|number| *number >= 0.0 && number.is_finite())
        {
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "`{place}` gives `at` as {:?}, and `at` is two numbers of at least 0",
                    self.at
                ),
                "give `at` as [x, y] in the image's pixels, from its top left corner",
            ));
        }
        if let Some(size) = self.size
            && !size
                .iter()
                .all(|number| *number > 0.0 && number.is_finite())
        {
            return Err(Failure::new(
                Code::BadContent,
                format!("`{place}` gives `size` as {size:?}, and `size` is two numbers above 0"),
                "give `size` as [width, height] in the image's pixels, or leave it out to ring the point `at`",
            ));
        }
        if let Some(label) = &self.label {
            check_label(&format!("label of `{place}`"), label)?;
        }
        Ok(())
    }
}

/// Whether an image's `marks` keep their rules: at most [`MAX_MARKS`], [`Code::TooLarge`] otherwise, then each as
/// [`Mark::check`] checks it, in their order. That the item is an image, [`check_marks_kind`] checks.
pub fn check_marks(marks: &[Mark]) -> Result<(), Failure> {
    if marks.len() > MAX_MARKS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the item has {} marks, past the cap of {MAX_MARKS}",
                marks.len()
            ),
            "mark the regions the person should look at now, or frame the whole item with `mark`",
        ));
    }
    for (index, mark) in marks.iter().enumerate() {
        mark.check(&format!("marks[{index}]"))?;
    }
    Ok(())
}

/// Whether an item of the kind `kind` can have `marks`: only an image has regions to mark, [`Code::BadContent`]
/// otherwise, whose hint for a code view says that its marks go inside its content ([`CodeView::marks`]). No marks
/// fit every kind.
pub fn check_marks_kind(kind: &str, marks: &[Mark]) -> Result<(), Failure> {
    if marks.is_empty() || kind == "image" {
        return Ok(());
    }
    let hint = if kind == "code" {
        "a code view's marks go inside its content, as `marks` beside its `lines`, each {\"line\": n} or \
         {\"lines\": [first, last]}; frame the whole item with `mark`: true"
    } else {
        "leave `marks` out, and frame the whole item with `mark`: true"
    };
    Err(Failure::new(
        Code::BadContent,
        format!("a {kind} takes no `marks`: they are regions of an image, in its pixels"),
        hint,
    ))
}

/// The item that takes a board's marks past [`MAX_BOARD_MARKS`] together, when they pass it: of the items whose
/// numbers of marks `marks` gives, counted in their order after `before` marks held elsewhere, the first that has
/// marks and takes the count past the cap, by its position in `marks`, with what is told of it, [`Code::TooLarge`].
/// None while they keep within it, and none when no item counted has marks: what passes it then is held elsewhere,
/// so that a change that brings no marks, as one that takes them away, is never refused by it. The canvas and the
/// command line count a document's marks in its order ([`board_marks_problem`]), and the canvas counts those a patch
/// brings after those it leaves as they were, so that what it tells is something the patch brings.
pub fn past_board_marks(before: usize, marks: &[usize]) -> Option<(usize, Failure)> {
    let total = before + marks.iter().sum::<usize>();
    if total <= MAX_BOARD_MARKS {
        return None;
    }
    let mut counted = before;
    let past = marks.iter().position(|count| {
        counted += count;
        *count > 0 && counted > MAX_BOARD_MARKS
    })?;
    let failure = Failure::new(
        Code::TooLarge,
        format!(
            "the board's images hold {total} marks together, past the {MAX_BOARD_MARKS} a board's images hold, and \
             this item, with {}, takes them past it",
            marks[past]
        ),
        "mark only the regions the person should look at now: take the marks off images done with, by a patch's \
         `set` with `marks` null, or frame a whole item with `mark`",
    );
    Some((past, failure))
}

/// The problem of a document whose images' marks pass [`MAX_BOARD_MARKS`] together ([`past_board_marks`]), counted in
/// the document's order, told at the marks of the item that takes them past it, such as `items[3].marks`. `items` are
/// the document's items that have no problem of their own, each with its place among the document's items, its id and
/// its marks; an item's marks past [`MAX_MARKS`] are a problem of its own ([`Item::check_marks`]), and are not
/// counted. The canvas and the command line check a document with it after each item's own problems and those of its
/// state, its actions and its expressions, just before
/// [`board_expression_problem`](crate::board_expression_problem), so that both tell the same problems in the same
/// order.
pub fn board_marks_problem<'a>(
    items: impl IntoIterator<Item = (usize, &'a Id, &'a [Mark])>,
) -> Option<Problem> {
    let items: Vec<(usize, &Id, &[Mark])> = items.into_iter().collect();
    let marks: Vec<usize> = items.iter().map(|(_, _, marks)| marks.len()).collect();
    let (past, failure) = past_board_marks(0, &marks)?;
    let (index, id, _) = items[past];
    Some(Problem::new(
        format!("items[{index}].marks"),
        Some(id),
        failure,
    ))
}

/// What an item shows, by its `kind`: the content itself, or, in place of the kind's own field, the `hash` of a
/// content the canvas's store holds ([`Content::Stored`]); or a control the person operates ([`Control`]).
///
/// It is read through a flat shape of every kind's fields, so that serde reads a large table straight into place
/// rather than copying it into a tree first, as it does for an enum whose tag decides its shape. A table's columns
/// and cells are counted as they are read, and reading stops past [`MAX_TABLE_COLUMNS`] or [`MAX_TABLE_CELLS`]; a
/// styled text's spans and a code view's lines and spans so too, past [`MAX_SPANS`](crate::MAX_SPANS) and
/// [`MAX_CODE_LINES`](crate::MAX_CODE_LINES). It is written as the same flat object: `kind`, and the fields it has.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "ContentWire")]
pub enum Content {
    /// Plain text, shown as written.
    Text {
        /// The text.
        text: String,
    },
    /// Markdown, rendered.
    Markdown {
        /// The Markdown source.
        markdown: String,
    },
    /// A PNG or JPEG image.
    Image {
        /// The image file's bytes.
        image: Bytes,
        /// Words that stand in for the image where it cannot be seen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<String>,
    },
    /// A table.
    Table {
        /// The columns' names, left to right.
        columns: Vec<String>,
        /// The rows, top to bottom, each with one cell per column.
        rows: Vec<Vec<Cell>>,
    },
    /// A styled text: spans in colours, drawn as one wrapped flow ([`Span`]).
    Styled {
        /// The spans, in their order.
        spans: Vec<Span>,
    },
    /// A code view: lines numbered, marked, and in a diff added and removed ([`CodeView`]).
    Code(CodeView),
    /// A drawing: shapes in its own units, in a view box the canvas scales ([`Drawing`]).
    Draw(Drawing),
    /// A sound (canvas #30): a WAV or an OGG Vorbis the store holds, named by its hash, or a tone the canvas makes,
    /// with a button that plays it ([`Sound`]). Its file is never carried in the item: `content_put` keeps it first.
    Sound(Sound),
    /// A 3D view (canvas #22): models the store holds, named by their hashes, placed and seen through a camera
    /// ([`Scene`]). Held as it is put: its models are read from the store when it is. Boxed, as it is the largest
    /// content.
    Scene(Box<Scene>),
    /// A content the canvas's store holds already, named by its hash in place of the kind's own field, so that it
    /// travels once: `content_put` keeps one and answers its hash. Its bytes are what [`Content::stored`] gives for the
    /// kind: a text's UTF-8, an image's file, a table as the JSON object of its columns and rows, a styled text, a code
    /// view or a drawing as the JSON object of its fields. The canvas checks them as the kind when an item names them.
    Stored {
        /// The kind it shows as.
        kind: Kind,
        /// The content's hash.
        hash: ContentHash,
        /// For an image, words that stand in for it where it cannot be seen.
        alt: Option<String>,
    },
    /// A feed: a conversation's entries, which the agent adds with `say` and the person writes in its field when it
    /// has `chat` ([`Feed`]). It has no content for the store, as a control has none: the board holds it as it is put,
    /// and its entries beside the board.
    Feed(Feed),
    /// A control the person operates, which shows a value of the board's state and changes it. It has no content
    /// for the store: the board holds it as it is put.
    Control(Control),
}

impl Serialize for Content {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut flat = ContentOut {
            kind: self.kind(),
            ..ContentOut::default()
        };
        match self {
            Self::Text { text } => flat.text = Some(text),
            Self::Markdown { markdown } => flat.markdown = Some(markdown),
            Self::Image { image, alt } => {
                flat.image = Some(image);
                flat.alt = alt.as_deref();
            }
            Self::Table { columns, rows } => {
                flat.columns = Some(columns);
                flat.rows = Some(rows);
            }
            Self::Styled { spans } => flat.spans = Some(spans),
            Self::Code(view) => {
                flat.lines = Some(&view.lines);
                flat.first = (view.first != 1).then_some(view.first);
                flat.diff = view.diff.then_some(true);
                flat.marks = (!view.marks.is_empty()).then_some(&view.marks);
            }
            Self::Draw(drawing) => {
                flat.view = Some(&drawing.view);
                flat.size = drawing.size.as_ref();
                flat.shapes = Some(&drawing.shapes);
            }
            Self::Sound(sound) => {
                match &sound.source {
                    SoundSource::Stored(hash) => flat.hash = Some(hash),
                    SoundSource::Tone(tone) => flat.tone = Some(tone),
                    SoundSource::Synth(synth) => flat.synth = Some(synth),
                }
                flat.label = sound.label.as_deref();
                flat.looped = sound.looped.then_some(true);
                flat.volume = sound.volume;
            }
            Self::Scene(scene) => {
                flat.nodes = Some(&scene.nodes);
                flat.camera = scene.camera.as_ref();
                flat.size = scene.size.as_ref();
                flat.background = scene.background.as_deref();
                flat.ground = scene.ground.as_ref();
                flat.ambient = scene.ambient;
                flat.tonemapping = scene.tonemapping;
                flat.orbit = scene.orbit;
            }
            Self::Stored { hash, alt, .. } => {
                flat.hash = Some(hash);
                flat.alt = alt.as_deref();
            }
            Self::Feed(feed) => flat.chat = feed.chat.then_some(true),
            Self::Control(control) => return control.serialize(serializer),
        }
        flat.serialize(serializer)
    }
}

/// The flat shape a [`Content`] is written in: `kind`, and the fields it has.
#[derive(Default, Serialize)]
struct ContentOut<'a> {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    markdown: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<&'a Bytes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    columns: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<&'a [Vec<Cell>]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spans: Option<&'a [Span]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<&'a [CodeLine]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    marks: Option<&'a [CodeMark]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<&'a [f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<&'a [f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shapes: Option<&'a [Shape]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<&'a ContentHash>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alt: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tone: Option<&'a Tone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    synth: Option<&'a Synth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<&'a str>,
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    looped: Option<bool>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    volume: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nodes: Option<&'a [SceneNode]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    camera: Option<&'a SceneCamera>,
    #[serde(skip_serializing_if = "Option::is_none")]
    background: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ground: Option<&'a Ground>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    ambient: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tonemapping: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    orbit: Option<bool>,
}

/// The kinds an item can be, as `kind` names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Plain text.
    Text,
    /// Markdown.
    Markdown,
    /// A PNG or JPEG image.
    Image,
    /// A table.
    Table,
    /// A styled text.
    Styled,
    /// A code view.
    Code,
    /// A drawing.
    Draw,
    /// A sound (canvas #30).
    Sound,
    /// A 3D view (canvas #22).
    Scene,
    /// A feed: a conversation's entries.
    Feed,
    /// A button, a control.
    Button,
    /// A toggle, a control.
    Toggle,
    /// A choice, a control.
    Choice,
    /// A slider, a control.
    Slider,
    /// A number, a control.
    Number,
    /// A text field, a control.
    Field,
    /// A clock's transport, a control (canvas #49).
    Transport,
}

impl Kind {
    /// Every kind, in the order of [`Content::KINDS`].
    pub const ALL: [Self; 17] = [
        Self::Text,
        Self::Markdown,
        Self::Image,
        Self::Table,
        Self::Styled,
        Self::Code,
        Self::Draw,
        Self::Sound,
        Self::Scene,
        Self::Feed,
        Self::Button,
        Self::Toggle,
        Self::Choice,
        Self::Slider,
        Self::Number,
        Self::Field,
        Self::Transport,
    ];

    /// The kind's name, as `kind` carries it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Image => "image",
            Self::Table => "table",
            Self::Styled => "styled",
            Self::Code => "code",
            Self::Draw => "draw",
            Self::Sound => "sound",
            Self::Scene => "scene",
            Self::Feed => "feed",
            Self::Button => "button",
            Self::Toggle => "toggle",
            Self::Choice => "choice",
            Self::Slider => "slider",
            Self::Number => "number",
            Self::Field => "field",
            Self::Transport => "transport",
        }
    }

    /// The kind named `name`, if there is one.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Whether it is a control, which the person operates and the store holds no content of
    /// ([`Control::KINDS`]).
    pub fn is_control(self) -> bool {
        Control::KINDS.contains(&self.name())
    }

    /// The most bytes the store may hold of a content of this kind (canvas #60): [`MAX_PARTED_BYTES`] for an image's
    /// file and a sound's, which a client puts in parts past [`MAX_CONTENT_BYTES`], and [`MAX_CONTENT_BYTES`] for any
    /// other, whose own caps of cells, spans, lines and points bind well before it, and whose JSON costs many times its
    /// size as it is read. A kind that holds no content in the store has the smaller cap too.
    pub fn most_bytes(self) -> u64 {
        match self {
            Self::Image | Self::Sound => MAX_PARTED_BYTES,
            _ => MAX_CONTENT_BYTES as u64,
        }
    }
}

impl Content {
    /// Every kind's name, as `kind` carries it: the seven kinds of content, the sound, the feed, then the controls
    /// ([`Control::KINDS`]).
    pub const KINDS: [&'static str; 17] = [
        "text",
        "markdown",
        "image",
        "table",
        "styled",
        "code",
        "draw",
        "sound",
        "scene",
        "feed",
        "button",
        "toggle",
        "choice",
        "slider",
        "number",
        "field",
        "transport",
    ];

    /// The kind's name, as `kind` carries it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Markdown { .. } => "markdown",
            Self::Image { .. } => "image",
            Self::Table { .. } => "table",
            Self::Styled { .. } => "styled",
            Self::Code(_) => "code",
            Self::Draw(_) => "draw",
            Self::Sound(_) => "sound",
            Self::Scene(_) => "scene",
            Self::Stored { kind, .. } => kind.name(),
            Self::Feed(_) => "feed",
            Self::Control(control) => control.kind(),
        }
    }

    /// Whether the canvas can show this: no content past [`MAX_CONTENT_BYTES`], an image in a format it reads, a
    /// table whose rows and columns agree and that keeps to [`MAX_TABLE_COLUMNS`] and [`MAX_TABLE_CELLS`], a styled
    /// text as [`check_styled`] checks it, a code view as [`CodeView::check`] checks it, a drawing as
    /// [`Drawing::check`] checks it, a control as
    /// [`Control::check`] checks it, a sound as [`Sound::check`] checks it; a feed has nothing to check. A content
    /// named by its hash is checked by the canvas, from its store, when an item names it, and so is a sound's file.
    pub fn check(&self) -> Result<(), Failure> {
        match self {
            Self::Stored { .. } | Self::Feed(_) => Ok(()),
            Self::Control(control) => control.check(),
            Self::Sound(sound) => sound.check(),
            Self::Scene(scene) => scene.check(),
            _ => self.stored().map(drop),
        }
    }

    /// The content as the canvas keeps it, once [checked](Content::check): the bytes a held item's `hash` names
    /// and its `size` counts. A text's or a Markdown source's UTF-8, an image's file, a table as the JSON object of
    /// its `columns` and `rows` ([`StoredTable`]), a styled text as the JSON object of its `spans` ([`StoredStyled`]),
    /// and a code view and a drawing as the JSON object of its fields ([`CodeView`], [`Drawing`]). A content named by
    /// its hash carries no
    /// bytes: the store holds them, and asking for them here is a bug; and so is asking for a control's or a feed's,
    /// which have none.
    pub fn stored(&self) -> Result<Cow<'_, [u8]>, Failure> {
        let stored = match self {
            Self::Text { text } => Cow::Borrowed(text.as_bytes()),
            Self::Markdown { markdown } => Cow::Borrowed(markdown.as_bytes()),
            Self::Image { image, .. } => {
                if ImageFormat::sniff(image.as_slice()).is_none() {
                    return Err(Failure::new(
                        Code::BadContent,
                        "the image is neither a PNG nor a JPEG",
                        "convert it to PNG or JPEG first",
                    ));
                }
                Cow::Borrowed(image.as_slice())
            }
            Self::Table { columns, rows } => {
                check_table(columns, rows)?;
                Cow::Owned(as_json(&StoredTable { columns, rows }, "table")?)
            }
            Self::Styled { spans } => {
                check_styled(spans)?;
                Cow::Owned(as_json(&StoredStyled { spans }, "styled text")?)
            }
            Self::Code(view) => {
                view.check()?;
                Cow::Owned(as_json(view, "code view")?)
            }
            Self::Draw(drawing) => {
                drawing.check()?;
                Cow::Owned(as_json(drawing, "drawing")?)
            }
            Self::Stored { hash, .. } => {
                return Err(Failure::new(
                    Code::Internal,
                    format!(
                        "the content `{hash}` is named by its hash, and its bytes are in the canvas's store"
                    ),
                    "this is a bug: report it with the call",
                ));
            }
            Self::Control(control) => {
                return Err(Failure::new(
                    Code::Internal,
                    format!(
                        "a {} is a control, which the board holds as it is put, and has no content for the store",
                        control.kind()
                    ),
                    "this is a bug: report it with the call",
                ));
            }
            Self::Feed(_) => {
                return Err(Failure::new(
                    Code::Internal,
                    "a feed is held as it is put, its entries beside the board, and has no content for the store",
                    "this is a bug: report it with the call",
                ));
            }
            Self::Sound(_) => {
                return Err(Failure::new(
                    Code::Internal,
                    "a sound is held as it is put, its file named by its hash, and has no content of its own for \
                     the store",
                    "this is a bug: report it with the call",
                ));
            }
            Self::Scene(_) => {
                return Err(Failure::new(
                    Code::Internal,
                    "a scene is held as it is put, its models named by their hashes, and has no content of its own \
                     for the store",
                    "this is a bug: report it with the call",
                ));
            }
        };
        if stored.len() > MAX_CONTENT_BYTES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the {} holds {} bytes, past the cap of {MAX_CONTENT_BYTES}",
                    match self.kind() {
                        "styled" => "styled text",
                        "code" => "code view",
                        "draw" => "drawing",
                        kind => kind,
                    },
                    stored.len()
                ),
                "show less at once: scale an image down, or split a text or a table over several items",
            ));
        }
        Ok(stored)
    }
}

/// `content`, a `what` as the store keeps it, written as JSON.
fn as_json(content: &impl Serialize, what: &str) -> Result<Vec<u8>, Failure> {
    serde_json::to_vec(content).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the {what} could not be written as JSON: {error}"),
            format!("this is a bug in the canvas: report it with the {what}"),
        )
    })
}

/// A table as the canvas keeps it, and reads it back: `{"columns": [...], "rows": [[...], ...]}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredTable<C = Vec<String>, R = Vec<Vec<Cell>>> {
    /// The columns' names, left to right.
    pub columns: C,
    /// The rows, top to bottom, each with one cell per column.
    pub rows: R,
}

/// Whether a table's rows and columns agree, and the table keeps to its caps.
fn check_table(columns: &[String], rows: &[Vec<Cell>]) -> Result<(), Failure> {
    let hint = "give the table at least one column, and every row one cell per column; an empty cell is null";
    if columns.is_empty() {
        return Err(Failure::new(
            Code::BadContent,
            "the table has no columns",
            hint,
        ));
    }
    if let Some((index, row)) = rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.len() != columns.len())
    {
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "row {} has {} cells and the table {} columns",
                index + 1,
                row.len(),
                columns.len()
            ),
            hint,
        ));
    }
    let cells = rows.len().saturating_mul(columns.len() + 1);
    if columns.len() > MAX_TABLE_COLUMNS || cells > MAX_TABLE_CELLS {
        return Err(table_too_large());
    }
    Ok(())
}

fn table_too_large() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "a table holds at most {MAX_TABLE_COLUMNS} columns and {MAX_TABLE_CELLS} cells, each row counting as one \
             cell more"
        ),
        "show the part that matters, or split the table over several items",
    )
}

/// The failure for the tables of one call that hold more cells together than one table may ([`SharedCells`]).
fn tables_too_large() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the tables one call carries hold at most {MAX_TABLE_CELLS} cells together, each row counting as one \
             cell more"
        ),
        "name a large table by its hash: keep it with `content_put` first, as `canvas board apply` does with a \
         table it reads from a file",
    )
}

thread_local! {
    /// The cells the tables read on this thread may still hold together, while a [`SharedCells`] lives; none
    /// otherwise, when each table has [`MAX_TABLE_CELLS`] of its own.
    static SHARED_CELLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// While it lives, the tables read on this thread take their cells from one budget of [`MAX_TABLE_CELLS`], so that
/// the tables of one call hold no more together than one table may: the canvas reads a `board_apply` or a
/// `board_patch` so, which may carry many, and a client reads a document or a patch so before it sends one. A table
/// read past what is left is refused as one past its caps is ([`content_cap_failure`]). The styled texts and code
/// views a call carries take their spans from one budget of [`MAX_SPANS`](crate::MAX_SPANS) the same way, and its
/// drawings their shapes and points from one budget of [`MAX_DRAW_SHAPES`](crate::MAX_DRAW_SHAPES) and
/// [`MAX_DRAW_POINTS`](crate::MAX_DRAW_POINTS); one read from a file's or the store's bytes
/// ([`read_styled`](crate::read_styled), [`read_code`](crate::read_code), [`read_draw`](crate::read_draw)) travels
/// by its hash and keeps a budget of its own. It belongs to the thread it began on.
pub struct SharedCells {
    /// What was left when it began, given back when it ends.
    before: Option<usize>,
    /// What was left of the spans' budget when it began, given back when it ends.
    spans_before: Option<usize>,
    /// What was left of the drawings' budget when it began, given back when it ends.
    draw_before: Option<[usize; 2]>,
    /// Not sent to another thread, whose budget it is not.
    _here: std::marker::PhantomData<*const ()>,
}

impl SharedCells {
    /// Begins one budget for the tables read on this thread from now on, one for the styled texts and code views,
    /// and one for the drawings.
    pub fn begin() -> Self {
        Self {
            before: SHARED_CELLS.replace(Some(MAX_TABLE_CELLS)),
            spans_before: span::begin_shared(),
            draw_before: draw::begin_shared(),
            _here: std::marker::PhantomData,
        }
    }
}

impl Drop for SharedCells {
    fn drop(&mut self) {
        SHARED_CELLS.set(self.before);
        span::end_shared(self.spans_before);
        draw::end_shared(self.draw_before);
    }
}

/// A table as the canvas's store keeps it, the JSON object of its `columns` and `rows` ([`StoredTable`]), read with
/// its columns and cells counted as they are read, and checked as a put of the table is. A content named by its hash
/// as a table is read so, as nothing but its hash says what the bytes are.
pub fn read_table(bytes: &[u8]) -> Result<StoredTable, Failure> {
    let read: CappedTable = serde_json::from_slice(bytes).map_err(|error| {
        content_cap_failure(&error).unwrap_or_else(|| {
            Failure::new(
                Code::BadContent,
                format!("the content is not a table as the canvas keeps one: {error}"),
                "a table in the store is the JSON object of its columns and rows, which `canvas content put --kind \
                 table` writes from CSV or JSON",
            )
        })
    })?;
    let (columns, rows) = (
        read.columns.unwrap_or_default(),
        read.rows.unwrap_or_default(),
    );
    check_table(&columns, &rows)?;
    Ok(StoredTable { columns, rows })
}

/// A stored table as [`read_table`] reads it: both fields must be there, each counted against the caps.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CappedTable {
    #[serde(deserialize_with = "capped_columns")]
    columns: Option<Vec<String>>,
    #[serde(deserialize_with = "capped_rows")]
    rows: Option<Vec<Vec<Cell>>>,
}

/// The failure for a read that stopped where a content passed its caps, when `error` is that; `None` for any other
/// fault, which is one of shape. A table's columns and cells, a styled text's spans, and a code view's lines, spans
/// and marks are counted as they are read; the caps are the one fault reading finds that is not a shape, and they
/// keep the code [`Code::TooLarge`] that [`Content::check`] gives them, wherever an item is read: in a call, or in a
/// document a client reads.
pub fn content_cap_failure(error: &serde_json::Error) -> Option<Failure> {
    let message = error.to_string();
    [table_too_large(), tables_too_large()]
        .into_iter()
        .find(|failure| message.starts_with(&failure.message))
        .map(|failure| Failure {
            message: message.clone(),
            ..failure
        })
        .or_else(|| span::cap_failure(error))
        .or_else(|| draw::cap_failure(error))
}

/// The flat shape [`Content`] is read through: the kind, and every kind's fields, of which the kind's own must be
/// there and no other: its content, or `hash` in its place; or a control's fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentWire {
    kind: Kind,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    image: Option<Bytes>,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default, deserialize_with = "capped_columns")]
    columns: Option<Vec<String>>,
    #[serde(default, deserialize_with = "capped_rows")]
    rows: Option<Vec<Vec<Cell>>>,
    #[serde(default, deserialize_with = "capped_spans")]
    spans: Option<Vec<Span>>,
    #[serde(default)]
    first: Option<u64>,
    #[serde(default)]
    diff: Option<bool>,
    #[serde(default, deserialize_with = "capped_marks")]
    marks: Option<Vec<CodeMark>>,
    #[serde(default)]
    view: Option<[f64; 4]>,
    #[serde(default)]
    size: Option<[f64; 2]>,
    #[serde(default, deserialize_with = "capped_shapes")]
    shapes: Option<Vec<Shape>>,
    #[serde(default)]
    hash: Option<ContentHash>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    value: Option<Id>,
    #[serde(default)]
    y_value: Option<Id>,
    #[serde(default)]
    options: Option<Vec<ChoiceOption>>,
    #[serde(default)]
    style: Option<ChoiceStyle>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    step: Option<f64>,
    /// A text field's number of lines, or a code view's lines.
    #[serde(default, deserialize_with = "wire_lines")]
    lines: Option<WireLines>,
    #[serde(default)]
    placeholder: Option<String>,
    #[serde(default)]
    chat: Option<bool>,
    #[serde(default)]
    clock: Option<Id>,
    #[serde(default)]
    range: Option<[f64; 2]>,
    #[serde(default)]
    tone: Option<Tone>,
    #[serde(default)]
    synth: Option<Synth>,
    #[serde(default, rename = "loop")]
    looped: Option<bool>,
    #[serde(default)]
    volume: Option<f64>,
    #[serde(default)]
    nodes: Option<Vec<SceneNode>>,
    #[serde(default)]
    camera: Option<SceneCamera>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    ground: Option<Ground>,
    #[serde(default)]
    ambient: Option<f64>,
    #[serde(default)]
    tonemapping: Option<bool>,
    #[serde(default)]
    orbit: Option<bool>,
}

impl TryFrom<ContentWire> for Content {
    type Error = String;

    fn try_from(wire: ContentWire) -> Result<Self, Self::Error> {
        let name = wire.kind.name();
        let present = [
            ("text", wire.text.is_some()),
            ("markdown", wire.markdown.is_some()),
            ("image", wire.image.is_some()),
            ("columns", wire.columns.is_some()),
            ("rows", wire.rows.is_some()),
            ("spans", wire.spans.is_some()),
            ("first", wire.first.is_some()),
            ("diff", wire.diff.is_some()),
            ("marks", wire.marks.is_some()),
            ("view", wire.view.is_some()),
            ("size", wire.size.is_some()),
            ("shapes", wire.shapes.is_some()),
            ("hash", wire.hash.is_some()),
            ("alt", wire.alt.is_some()),
            ("label", wire.label.is_some()),
            ("value", wire.value.is_some()),
            ("options", wire.options.is_some()),
            ("style", wire.style.is_some()),
            ("min", wire.min.is_some()),
            ("max", wire.max.is_some()),
            ("step", wire.step.is_some()),
            ("y_value", wire.y_value.is_some()),
            ("lines", wire.lines.is_some()),
            ("placeholder", wire.placeholder.is_some()),
            ("chat", wire.chat.is_some()),
            ("clock", wire.clock.is_some()),
            ("range", wire.range.is_some()),
            ("tone", wire.tone.is_some()),
            ("synth", wire.synth.is_some()),
            ("loop", wire.looped.is_some()),
            ("volume", wire.volume.is_some()),
            ("nodes", wire.nodes.is_some()),
            ("camera", wire.camera.is_some()),
            ("background", wire.background.is_some()),
            ("ground", wire.ground.is_some()),
            ("ambient", wire.ambient.is_some()),
            ("tonemapping", wire.tonemapping.is_some()),
            ("orbit", wire.orbit.is_some()),
        ];
        // The kind's own fields, those that carry its content first, in the order `describe` lists them. A control
        // carries no content: its fields are all its own.
        let (carry, own): (&[&str], &[&str]) = match wire.kind {
            Kind::Text => (&["text"], &["text", "hash"]),
            Kind::Markdown => (&["markdown"], &["markdown", "hash"]),
            Kind::Image => (&["image"], &["image", "hash", "alt"]),
            Kind::Table => (&["columns", "rows"], &["columns", "rows", "hash"]),
            Kind::Styled => (&["spans"], &["spans", "hash"]),
            Kind::Code => (
                &["lines", "first", "diff", "marks"],
                &["lines", "first", "diff", "marks", "hash"],
            ),
            Kind::Draw => (
                &["view", "size", "shapes"],
                &["view", "size", "shapes", "hash"],
            ),
            Kind::Button | Kind::Toggle => (&[], &["label", "value"]),
            Kind::Choice => (&[], &["label", "value", "options", "style"]),
            Kind::Slider => (&[], &["label", "value", "y_value", "min", "max", "step"]),
            Kind::Number => (&[], &["label", "value", "min", "max", "step"]),
            Kind::Field => (&[], &["label", "value", "lines", "placeholder"]),
            Kind::Feed => (&[], &["chat"]),
            Kind::Transport => (&[], &["label", "clock", "range"]),
            Kind::Sound => (&[], &["tone", "hash", "synth", "label", "loop", "volume"]),
            Kind::Scene => (
                &[],
                &[
                    "nodes",
                    "camera",
                    "size",
                    "background",
                    "ground",
                    "ambient",
                    "tonemapping",
                    "orbit",
                ],
            ),
        };
        if let Some((field, _)) = present
            .iter()
            .find(|(field, here)| *here && !own.contains(field))
        {
            return Err(format!(
                "a {name} item has no `{field}`; its fields are {}",
                own.join(", ")
            ));
        }
        if wire.kind.is_control() {
            return control(wire).map(Self::Control);
        }
        if wire.kind == Kind::Feed {
            return Ok(Self::Feed(Feed {
                chat: wire.chat.unwrap_or(false),
            }));
        }
        if wire.kind == Kind::Scene {
            return Ok(Self::Scene(Box::new(Scene {
                nodes: wire.nodes.ok_or_else(|| {
                    format!(
                        "a {name} item needs `nodes`, such as [{{\"box\": [1, 1, 1]}}] or [{{\"model\": \"<hash>\"}}], \
                         the hash of a GLB the canvas's store holds"
                    )
                })?,
                camera: wire.camera,
                size: wire.size,
                background: wire.background,
                ground: wire.ground,
                ambient: wire.ambient,
                tonemapping: wire.tonemapping,
                orbit: wire.orbit,
            })));
        }
        if wire.kind == Kind::Sound {
            let source = match (wire.hash, wire.tone, wire.synth) {
                (Some(hash), None, None) => SoundSource::Stored(hash),
                (None, Some(tone), None) => SoundSource::Tone(tone),
                (None, None, Some(synth)) => SoundSource::Synth(Box::new(synth)),
                (None, None, None) => {
                    return Err(format!(
                        "a {name} item needs `hash`, a WAV or an OGG the canvas's store holds, `tone`, such as \
                         {{\"shape\": \"sine\", \"hz\": 440, \"secs\": 0.5}}, or `synth`, a symbios-audio \
                         patch with a note"
                    ));
                }
                _ => {
                    return Err(format!(
                        "a {name} item gives one of `hash`, a file the canvas's store holds, `tone` and `synth`, \
                         not more"
                    ));
                }
            };
            return Ok(Self::Sound(Sound {
                source,
                label: wire.label,
                looped: wire.looped.unwrap_or(false),
                volume: wire.volume,
            }));
        }
        let carried = carry
            .iter()
            .any(|field| present.iter().any(|(given, here)| given == field && *here));
        let carries = listed(carry);
        if let Some(hash) = wire.hash {
            if carried {
                let place = if carry.len() == 1 { "its" } else { "their" };
                return Err(format!(
                    "a {name} item gives {carries}, or `hash` in {place} place, not both"
                ));
            }
            return Ok(Self::Stored {
                kind: wire.kind,
                hash,
                alt: wire.alt,
            });
        }
        if !carried {
            // A code view needs its lines, a drawing its view and shapes; the rest of what each carries may be left
            // out.
            let needs = match wire.kind {
                Kind::Code => listed(&["lines"]),
                Kind::Draw => listed(&["view", "shapes"]),
                _ => carries,
            };
            return Err(format!(
                "a {name} item needs {needs}, or `hash` for a content the canvas's store holds"
            ));
        }
        let missing = |field: &str| format!("a {name} item needs `{field}`");
        Ok(match wire.kind {
            Kind::Text => Self::Text {
                text: wire.text.ok_or_else(|| missing("text"))?,
            },
            Kind::Markdown => Self::Markdown {
                markdown: wire.markdown.ok_or_else(|| missing("markdown"))?,
            },
            Kind::Image => Self::Image {
                image: wire.image.ok_or_else(|| missing("image"))?,
                alt: wire.alt,
            },
            Kind::Table => Self::Table {
                columns: wire.columns.ok_or_else(|| missing("columns"))?,
                rows: wire.rows.ok_or_else(|| missing("rows"))?,
            },
            Kind::Styled => Self::Styled {
                spans: wire.spans.ok_or_else(|| missing("spans"))?,
            },
            Kind::Code => {
                let lines = match wire.lines {
                    Some(WireLines::Code(lines)) => lines,
                    Some(WireLines::Count(_)) => {
                        return Err(format!(
                            "a {name} item's `lines` is a list of lines, each a string, a list of spans or an object"
                        ));
                    }
                    None => return Err(missing("lines")),
                };
                Self::Code(CodeView {
                    lines,
                    first: wire.first.unwrap_or(1),
                    diff: wire.diff.unwrap_or(false),
                    marks: wire.marks.unwrap_or_default(),
                })
            }
            Kind::Draw => Self::Draw(Drawing {
                view: wire.view.ok_or_else(|| missing("view"))?,
                size: wire.size,
                shapes: wire.shapes.ok_or_else(|| missing("shapes"))?,
            }),
            // Read above, as a feed, a sound or a control.
            Kind::Feed
            | Kind::Sound
            | Kind::Scene
            | Kind::Button
            | Kind::Toggle
            | Kind::Choice
            | Kind::Slider
            | Kind::Number
            | Kind::Field
            | Kind::Transport => {
                return Err(format!("a {name} item is a control, and has no content"));
            }
        })
    }
}

/// The fields `fields`, each in backticks, as a sentence lists them: "`a`, `b` and `c`".
fn listed(fields: &[&str]) -> String {
    let named: Vec<String> = fields.iter().map(|field| format!("`{field}`")).collect();
    match named.split_last() {
        Some((last, before)) if !before.is_empty() => format!("{} and {last}", before.join(", ")),
        _ => named.join(""),
    }
}

/// A control read from the flat shape, its own fields checked already: each it needs must be there.
fn control(wire: ContentWire) -> Result<Control, String> {
    let name = wire.kind.name();
    let missing = |field: &str| format!("a {name} item needs `{field}`");
    let label = wire.label;
    if wire.kind == Kind::Transport {
        return Ok(Control::Transport(TransportControl {
            label,
            clock: wire.clock.ok_or_else(|| missing("clock"))?,
            range: wire.range,
        }));
    }
    if wire.kind == Kind::Button {
        // A button may leave out its value when its item has `do`, which the item's check sees.
        return Ok(Control::Button(Button {
            label: label.ok_or_else(|| missing("label"))?,
            value: wire.value,
        }));
    }
    let value = wire.value.ok_or_else(|| missing("value"))?;
    Ok(match wire.kind {
        Kind::Button | Kind::Transport => return Err(format!("a {name} item is read above")),
        Kind::Toggle => Control::Toggle(Toggle { label, value }),
        Kind::Choice => Control::Choice(crate::control::Choice {
            label,
            value,
            options: wire.options.ok_or_else(|| missing("options"))?,
            style: wire.style,
        }),
        Kind::Slider => Control::Slider(Slider {
            y_value: wire.y_value,
            label,
            value,
            min: wire.min.ok_or_else(|| missing("min"))?,
            max: wire.max.ok_or_else(|| missing("max"))?,
            step: wire.step,
        }),
        Kind::Number => Control::Number(Number {
            label,
            value,
            min: wire.min,
            max: wire.max,
            step: wire.step,
        }),
        Kind::Field => Control::Field(Field {
            label,
            value,
            lines: match wire.lines {
                None => None,
                Some(WireLines::Count(lines)) => Some(lines),
                Some(WireLines::Code(_)) => {
                    return Err(format!(
                        "a {name} item's `lines` is how many lines its box shows, a number, not a list of lines"
                    ));
                }
            },
            placeholder: wire.placeholder,
        }),
        Kind::Text
        | Kind::Markdown
        | Kind::Image
        | Kind::Table
        | Kind::Styled
        | Kind::Code
        | Kind::Draw
        | Kind::Sound
        | Kind::Scene
        | Kind::Feed => {
            return Err(format!("a {name} item is no control"));
        }
    })
}

/// A table's columns, read with their count capped.
fn capped_columns<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    struct Columns;

    impl<'de> Visitor<'de> for Columns {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of column names")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<String>, A::Error> {
            let mut columns = Vec::new();
            while let Some(column) = seq.next_element::<String>()? {
                if columns.len() == MAX_TABLE_COLUMNS {
                    return Err(de::Error::custom(table_too_large().message));
                }
                columns.push(column);
            }
            Ok(columns)
        }
    }

    deserializer.deserialize_seq(Columns).map(Some)
}

/// A table's rows, read with their cells counted against [`MAX_TABLE_CELLS`], each row as one cell more, and while a
/// [`SharedCells`] lives, against what the tables read before it left of their budget.
fn capped_rows<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Vec<Cell>>>, D::Error> {
    struct Rows;

    impl<'de> Visitor<'de> for Rows {
        type Value = Vec<Vec<Cell>>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of rows, each a list of cells")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Vec<Cell>>, A::Error> {
            let shared = SHARED_CELLS.get();
            let start = shared.map_or(MAX_TABLE_CELLS, |left| left.min(MAX_TABLE_CELLS));
            // Where what the tables before left binds tighter than a table's own cap, running out is theirs.
            let past = if start < MAX_TABLE_CELLS {
                tables_too_large
            } else {
                table_too_large
            };
            let mut budget = start;
            let mut rows = Vec::new();
            while let Some(row) = seq.next_element_seed(Row {
                budget: &mut budget,
                past,
            })? {
                rows.push(row);
            }
            if let Some(left) = shared {
                SHARED_CELLS.set(Some(left - (start - budget)));
            }
            Ok(rows)
        }
    }

    /// One row, taking one unit of the table's budget for itself and one for each cell, as they are read, and
    /// failing with `past` where the budget runs out.
    struct Row<'b> {
        budget: &'b mut usize,
        past: fn() -> Failure,
    }

    fn spend<E: de::Error>(budget: &mut usize, past: fn() -> Failure) -> Result<(), E> {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| E::custom(past().message))?;
        Ok(())
    }

    impl<'de> DeserializeSeed<'de> for Row<'_> {
        type Value = Vec<Cell>;

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Vec<Cell>, D::Error> {
            deserializer.deserialize_seq(self)
        }
    }

    impl<'de> Visitor<'de> for Row<'_> {
        type Value = Vec<Cell>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a row: a list of cells")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Cell>, A::Error> {
            spend(self.budget, self.past)?;
            let mut row = Vec::new();
            while let Some(cell) = seq.next_element::<Cell>()? {
                spend(self.budget, self.past)?;
                row.push(cell);
            }
            Ok(row)
        }
    }

    deserializer.deserialize_seq(Rows).map(Some)
}

/// One cell of a table: empty, a truth value, a number or text. On the wire it is plain JSON: `null`, `true`,
/// `3.5`, `"text"`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Cell {
    /// Nothing: `null`.
    Empty,
    /// `true` or `false`.
    Bool(bool),
    /// A number. A whole number that fits in 64 bits is kept exactly; any other number is kept as the nearest
    /// 64-bit floating-point value, so `1.50` reads back as `1.5`.
    Number(serde_json::Number),
    /// Text.
    Text(String),
}

/// Read by what the value is, with no copy first, as a table may hold many cells.
impl<'de> Deserialize<'de> for Cell {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CellVisitor;

        impl Visitor<'_> for CellVisitor {
            type Value = Cell;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a cell: null, true or false, a number, or a string")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Cell, E> {
                Ok(Cell::Empty)
            }

            fn visit_none<E: de::Error>(self) -> Result<Cell, E> {
                Ok(Cell::Empty)
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Cell, E> {
                Ok(Cell::Bool(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Cell, E> {
                Ok(Cell::Number(value.into()))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Cell, E> {
                Ok(Cell::Number(value.into()))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Cell, E> {
                serde_json::Number::from_f64(value)
                    .map(Cell::Number)
                    .ok_or_else(|| E::custom("a cell's number is finite"))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Cell, E> {
                Ok(Cell::Text(value.to_owned()))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Cell, E> {
                Ok(Cell::Text(value))
            }
        }

        deserializer.deserialize_any(CellVisitor)
    }
}

/// The image formats the canvas reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
}

impl ImageFormat {
    /// The format a file's first bytes announce, if it is one the canvas reads.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Self::Jpeg)
        } else {
            None
        }
    }
}

/// An item as a board holds it: what `board_get` answers. It describes its content rather than carrying it, so
/// that a board's answer stays short however much the board shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldItem {
    /// The item's id on its board.
    pub id: Id,
    /// The heading shown above the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The line shown below the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Whether the item is marked, as it was put ([`Item::mark`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mark: bool,
    /// An image's marked regions, as they were put ([`Item::marks`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// What the item shows, described.
    pub content: HeldContent,
    /// What it does by itself, `do` on the wire, as it was put ([`Item::actions`]).
    #[serde(rename = "do", default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    /// A styled text's links, as they were put ([`Item::links`]).
    #[serde(default, skip_serializing_if = "Links::is_empty")]
    pub links: Links,
    /// Its live properties, `live` on the wire, as they were put ([`Item::live`]).
    #[serde(default, skip_serializing_if = "Live::is_empty")]
    pub live: Live,
}

/// What a held item shows, by its `kind`: the canvas's copy of the content, named by a hash of it, with its size,
/// and what else describes it; or a control, as it was put.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HeldContent {
    /// Plain text.
    Text {
        /// The name of the canvas's copy: a hash of the text.
        hash: String,
        /// The text's length in bytes.
        size: u64,
    },
    /// Markdown.
    Markdown {
        /// The name of the canvas's copy: a hash of the source.
        hash: String,
        /// The source's length in bytes.
        size: u64,
    },
    /// An image.
    Image {
        /// The name of the canvas's copy: a hash of the file.
        hash: String,
        /// The file's format.
        format: ImageFormat,
        /// The file's length in bytes.
        size: u64,
        /// The image's width in pixels.
        width: u32,
        /// The image's height in pixels.
        height: u32,
        /// The words that stand in for the image.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<String>,
    },
    /// A table.
    Table {
        /// The name of the canvas's copy: a hash of the table.
        hash: String,
        /// The table's length in bytes, written as JSON.
        size: u64,
        /// The columns' names, left to right.
        columns: Vec<String>,
        /// How many rows it has.
        rows: u64,
    },
    /// A styled text.
    Styled {
        /// The name of the canvas's copy: a hash of the styled text.
        hash: String,
        /// The styled text's length in bytes, written as JSON.
        size: u64,
        /// How many spans it has.
        spans: u64,
        /// The names of the links its spans name, sorted, each once ([`span_links`](crate::span_links)): what a
        /// check of its item's `links` needs without reading the content again. None when no span names one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        links: Vec<String>,
    },
    /// A code view.
    Code {
        /// The name of the canvas's copy: a hash of the code view.
        hash: String,
        /// The code view's length in bytes, written as JSON.
        size: u64,
        /// How many lines it has.
        lines: u64,
        /// Whether it is a diff.
        diff: bool,
    },
    /// A drawing.
    Draw {
        /// The name of the canvas's copy: a hash of the drawing.
        hash: String,
        /// The drawing's length in bytes, written as JSON.
        size: u64,
        /// How many shapes it holds, its groups and what they hold counted.
        shapes: u64,
        /// Its view box, `[x, y, w, h]` in its own units ([`Drawing::view`]).
        view: [f64; 4],
        /// The size it is drawn at, `[w, h]` in points, as it was put ([`Drawing::size`]); none when it gives none,
        /// and it is drawn at its view's width and height.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drawn: Option<[f64; 2]>,
    },
    /// A sound (canvas #30): its file's hash, size and facts, read when it was put, its tone, or its synth's note; its
    /// length; and its label, whether it loops and its volume, as it was put.
    Sound {
        /// The hash of its file in the canvas's store; none for a tone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
        /// The file's length in bytes; none for a tone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        /// The file's format; none for a tone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<SoundFormat>,
        /// The tone, as it was put; none for a file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
        /// The synth's note, as it was put (canvas #65); none for a file and a tone. Boxed, as an item held is kept
        /// small.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        synth: Option<Box<Synth>>,
        /// How long it plays once, in seconds: a file's, as its header says, a tone's, or a synth's, its note held and
        /// let go, each name read as its field's default.
        secs: f64,
        /// The file's sample rate, in samples a second for each channel; none for a tone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rate: Option<u32>,
        /// The file's channels; none for a tone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channels: Option<u16>,
        /// The words beside its button, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Whether it loops, as it was put.
        #[serde(default, rename = "loop", skip_serializing_if = "std::ops::Not::not")]
        looped: bool,
        /// Its volume, as it was put; none for 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<f64>,
    },
    /// A 3D view (canvas #22), held as it was put, with the facts of each model it shows, read from the store when it
    /// was put, and the bounds of what its nodes show together.
    Scene {
        /// Its nodes, as they were put.
        nodes: Vec<SceneNode>,
        /// Its camera, as it was put; boxed, as it is the largest part of an item's content.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<Box<SceneCamera>>,
        /// Its size, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[f64; 2]>,
        /// Its background, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        /// Its ground, as it was put; boxed, as an item held is kept small.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ground: Option<Box<Ground>>,
        /// Its ambient light, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ambient: Option<f64>,
        /// Its tonemapping, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tonemapping: Option<bool>,
        /// Whether the person turns its camera, as it was put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orbit: Option<bool>,
        /// The facts of each model its nodes show, by its hash ([`ModelFacts`]).
        models: std::collections::BTreeMap<String, ModelFacts>,
        /// What its nodes show together, its models and its solids ([`Scene::bounds`]); none for a scene of lights
        /// alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bounds: Option<crate::scene::Bounds>,
    },
    /// A feed, held as it was put, with how many entries it has now, which only an answer gives.
    Feed {
        /// Whether the person writes into it, as it was put ([`Feed::chat`]).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        chat: bool,
        /// How many entries it has now, the agent's and the person's together, at most
        /// [`MAX_FEED_ENTRIES`](crate::MAX_FEED_ENTRIES): what `board_get` adds to the feed as it was put. The board
        /// holds none, as the entries are kept beside it, never in a revision.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entries: Option<u64>,
    },
    /// A control, held as it was put, its `kind` its own: read when the content is of none of the kinds above.
    #[serde(untagged)]
    Control(Control),
}

impl HeldItem {
    /// For a scene, its nodes and its camera as they were put, which tracks move (canvas #56); none for any other item.
    pub fn scene_of(&self) -> Option<crate::SceneOf<'_>> {
        match &self.content {
            HeldContent::Scene { nodes, camera, .. } => Some(crate::SceneOf {
                nodes,
                camera: camera.as_deref(),
            }),
            _ => None,
        }
    }

    /// The lists of actions it holds beside its `do`: its links, and a scene's nodes' ([`Lists`]).
    pub fn lists(&self) -> Lists<'_> {
        Lists {
            links: &self.links,
            nodes: match &self.content {
                HeldContent::Scene { nodes, .. } => nodes,
                _ => &[],
            },
        }
    }

    /// The item as `item_put` carries it, to be put again (canvas #93): every field as it was put; a content the
    /// store holds named by its kind and its hash, an image's with its `alt`; a sound by its file's hash, its tone or
    /// its synth, with its label, its loop and its volume; a 3D view, a feed and a control as they were put. What the
    /// canvas read of a content, its size and the facts beside it, is left out, as no content is put with them. Each
    /// field is named, so that one added to [`HeldContent`] is added here too. A hash that is not one, and a sound
    /// held with no file, tone or synth, or with more than one, which no canvas answers, are [`Code::Internal`].
    pub fn into_put(self) -> Result<Item, Failure> {
        let Self {
            id,
            title,
            caption,
            mark,
            marks,
            content,
            actions,
            links,
            live,
        } = self;
        let stored = |kind: Kind, hash: String, alt: Option<String>| {
            Ok::<_, Failure>(Content::Stored {
                kind,
                hash: held_hash(hash)?,
                alt,
            })
        };
        let content = match content {
            HeldContent::Text { hash, size: _ } => stored(Kind::Text, hash, None)?,
            HeldContent::Markdown { hash, size: _ } => stored(Kind::Markdown, hash, None)?,
            HeldContent::Image {
                hash,
                format: _,
                size: _,
                width: _,
                height: _,
                alt,
            } => stored(Kind::Image, hash, alt)?,
            HeldContent::Table {
                hash,
                size: _,
                columns: _,
                rows: _,
            } => stored(Kind::Table, hash, None)?,
            HeldContent::Styled {
                hash,
                size: _,
                spans: _,
                links: _,
            } => stored(Kind::Styled, hash, None)?,
            HeldContent::Code {
                hash,
                size: _,
                lines: _,
                diff: _,
            } => stored(Kind::Code, hash, None)?,
            HeldContent::Draw {
                hash,
                size: _,
                shapes: _,
                view: _,
                drawn: _,
            } => stored(Kind::Draw, hash, None)?,
            HeldContent::Sound {
                hash,
                size: _,
                format: _,
                tone,
                synth,
                secs: _,
                rate: _,
                channels: _,
                label,
                looped,
                volume,
            } => {
                let source = match (hash, tone, synth) {
                    (Some(hash), None, None) => SoundSource::Stored(held_hash(hash)?),
                    (None, Some(tone), None) => SoundSource::Tone(tone),
                    (None, None, Some(synth)) => SoundSource::Synth(synth),
                    _ => {
                        return Err(Failure::new(
                            Code::Internal,
                            format!(
                                "the canvas answered the sound `{id}` with no file, tone or synth, or with more \
                                 than one"
                            ),
                            HELD_BUG_HINT,
                        ));
                    }
                };
                Content::Sound(Sound {
                    source,
                    label,
                    looped,
                    volume,
                })
            }
            HeldContent::Scene {
                nodes,
                camera,
                size,
                background,
                ground,
                ambient,
                tonemapping,
                orbit,
                models: _,
                bounds: _,
            } => Content::Scene(Box::new(Scene {
                nodes,
                camera: camera.map(|camera| *camera),
                size,
                background,
                ground: ground.map(|ground| *ground),
                ambient,
                tonemapping,
                orbit,
            })),
            HeldContent::Feed { chat, entries: _ } => Content::Feed(Feed { chat }),
            HeldContent::Control(control) => Content::Control(control),
        };
        Ok(Item {
            id,
            title,
            caption,
            mark,
            marks,
            content,
            actions,
            links,
            live,
        })
    }
}

/// What a failure of the canvas's own answer is told to do.
const HELD_BUG_HINT: &str = "this is a bug in the canvas: report it with the command";

/// `hash` as a content's hash, as a held item names it: one that is not, which no canvas answers, is
/// [`Code::Internal`].
fn held_hash(hash: String) -> Result<ContentHash, Failure> {
    ContentHash::new(hash).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the canvas answered a content's hash that is not one: {error}"),
            HELD_BUG_HINT,
        )
    })
}

impl HeldContent {
    /// The kind's name, as `kind` carries it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Markdown { .. } => "markdown",
            Self::Image { .. } => "image",
            Self::Table { .. } => "table",
            Self::Styled { .. } => "styled",
            Self::Code { .. } => "code",
            Self::Draw { .. } => "draw",
            Self::Sound { .. } => "sound",
            Self::Scene { .. } => "scene",
            Self::Feed { .. } => "feed",
            Self::Control(control) => control.kind(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scenes_nodes_do_and_animations_clock_are_checked_as_an_items_lists_at_their_places() {
        let item: Item = serde_json::from_value(json!({
            "id": "view",
            "content": {"kind": "scene", "nodes": [
                {"box": [1, 1, 1], "id": "crate", "do": [{"set": {"picked": 1}}]},
                {"group": [{"box": [1, 1, 1], "id": "ball", "do": [{"clock": "drums", "transport": "play"}]}]},
                {"model": crate::ContentHash::of(b"walker").as_str(), "animation": {"name": "Walk", "clock": "beat"}}
            ]}
        }))
        .unwrap();
        let places: Vec<String> = item
            .lists()
            .each()
            .into_iter()
            .map(|(place, _)| place)
            .collect();
        assert_eq!(
            places,
            ["content.nodes[0].do", "content.nodes[1].group[0].do"]
        );
        let told = |problems: Vec<Problem>| -> Vec<(String, Code)> {
            problems
                .into_iter()
                .map(|problem| (problem.at, problem.code))
                .collect()
        };
        let none = |_: &Id| None;
        assert_eq!(
            told(crate::action_problems(
                [(0, &item.id, item.actions.as_slice(), item.lists())],
                &crate::Keys::default(),
                &[],
                none,
            )),
            [(
                "items[0].content.nodes[0].do[0].set.picked".to_owned(),
                Code::NoSuchState
            )]
        );
        let clocks: crate::Clocks =
            serde_json::from_value(json!({"song": {"tempo": 120}})).unwrap();
        assert_eq!(
            told(crate::clock_use_problems(
                [(
                    0,
                    &item.id,
                    item.actions.as_slice(),
                    item.lists(),
                    &item.live,
                    None
                )],
                None,
                &crate::Keys::default(),
                &[],
                &clocks,
            )),
            [
                (
                    "items[0].content.nodes[1].group[0].do[0].clock".to_owned(),
                    Code::NoSuchClock
                ),
                (
                    "items[0].content.nodes[2].animation.clock".to_owned(),
                    Code::NoSuchClock
                )
            ]
        );
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn round_trip(item: &Item, wire: serde_json::Value) {
        assert_eq!(serde_json::to_value(item).unwrap(), wire);
        assert_eq!(&serde_json::from_value::<Item>(wire.clone()).unwrap(), item);
        // From text as well as from a value: the flat shape reads either way.
        assert_eq!(
            &serde_json::from_str::<Item>(&wire.to_string()).unwrap(),
            item
        );
    }

    #[test]
    fn every_kind_is_one_tagged_object_and_reads_back_the_same() {
        round_trip(
            &Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("intro"),
                title: None,
                caption: None,
                content: Content::Text {
                    text: "Two ways to go.".into(),
                },
            },
            json!({ "id": "intro", "content": { "kind": "text", "text": "Two ways to go." } }),
        );
        round_trip(
            &Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("notes"),
                title: Some("Notes".into()),
                caption: None,
                content: Content::Markdown {
                    markdown: "# A\n\n- b".into(),
                },
            },
            json!({ "id": "notes", "title": "Notes", "content": { "kind": "markdown", "markdown": "# A\n\n- b" } }),
        );
        round_trip(
            &Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("before"),
                title: None,
                caption: Some("Before the change".into()),
                content: Content::Image {
                    image: Bytes(PNG.to_vec()),
                    alt: Some("the old hair".into()),
                },
            },
            json!({
                "id": "before",
                "caption": "Before the change",
                "content": { "kind": "image", "image": "iVBORw0KGgoAAAANSUhEUg==", "alt": "the old hair" }
            }),
        );
        round_trip(
            &Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("times"),
                title: None,
                caption: None,
                content: Content::Table {
                    columns: vec!["build".into(), "seconds".into(), "ok".into(), "note".into()],
                    rows: vec![vec![
                        Cell::Text("0.26.1".into()),
                        Cell::Number(serde_json::Number::from_f64(0.42).unwrap()),
                        Cell::Bool(true),
                        Cell::Empty,
                    ]],
                },
            },
            json!({
                "id": "times",
                "content": {
                    "kind": "table",
                    "columns": ["build", "seconds", "ok", "note"],
                    "rows": [["0.26.1", 0.42, true, null]]
                }
            }),
        );
    }

    #[test]
    fn an_items_do_reads_back_as_it_was_put_and_a_held_item_keeps_it() {
        for wire in [
            json!({"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "slide"}]}),
            json!({"id": "go", "content": {"kind": "button", "label": "Go", "value": "n"}, "do": [{"toggle": "on"}]}),
            json!({"id": "note", "content": {"kind": "field", "value": "text"}, "do": [{"send": "note", "values": ["text"]}]}),
            json!({"id": "intro", "content": {"kind": "text", "text": "hi"}, "do": [{"set": {"mode": "edit"}}]}),
        ] {
            let item: Item = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&item).unwrap(), wire);
            assert_eq!(item.check_do(), Ok(()), "{wire}");
        }
        let held: HeldItem = serde_json::from_value(json!({
            "id": "next",
            "content": {"kind": "button", "label": "Next"},
            "do": [{"step": "slide", "by": -1}]
        }))
        .unwrap();
        assert_eq!(held.actions.len(), 1);
        assert_eq!(
            serde_json::to_value(&held).unwrap()["do"],
            json!([{"step": "slide", "by": -1}])
        );
        // An empty `do` is none, and is written so.
        let none: Item = serde_json::from_value(
            json!({"id": "a", "content": {"kind": "text", "text": ""}, "do": []}),
        )
        .unwrap();
        assert!(serde_json::to_value(&none).unwrap().get("do").is_none());
    }

    #[test]
    fn a_do_on_a_kind_that_takes_none_or_a_button_with_neither_value_nor_do_is_refused() {
        let check =
            |wire: serde_json::Value| serde_json::from_value::<Item>(wire).unwrap().check_do();
        for kind in [
            json!({"kind": "toggle", "value": "on"}),
            json!({"kind": "choice", "value": "k", "options": ["A"]}),
            json!({"kind": "slider", "value": "v", "min": 0, "max": 1}),
            json!({"kind": "number", "value": "v"}),
        ] {
            let failure =
                check(json!({"id": "c", "content": kind, "do": [{"toggle": "x"}]})).unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(
                failure.message.contains(
                    "takes no `do`: a `when` on the value it changes does what one would"
                ),
                "{}",
                failure.message
            );
            assert!(failure.hint.contains("`when`"), "{}", failure.hint);
        }
        let bare =
            check(json!({"id": "b", "content": {"kind": "button", "label": "Go"}})).unwrap_err();
        assert_eq!(bare.code, Code::BadContent);
        assert!(
            bare.message.starts_with("a button needs `value`"),
            "{}",
            bare.message
        );
        let broken = check(json!({"id": "b", "content": {"kind": "button", "label": "Go"}, "do": [{"step": "n", "by": 0}]}))
            .unwrap_err();
        assert!(
            broken.message.starts_with("do[0]: a `step`'s `by`"),
            "{}",
            broken.message
        );
        // A 3D view takes one since canvas #23: its click picks a point of its scene, which the `send` carries.
        let scene = check(
            json!({"id": "v", "content": {"kind": "scene", "nodes": [{"box": [1, 1, 1]}]}, "do": [{"send": "spot"}]}),
        );
        assert_eq!(scene, Ok(()));
        let stored = check(
            json!({"id": "p", "content": {"kind": "image", "hash": "4a7d1ed414474e40c3b2a19f0e5d6c7b"}, "do": [{"toggle": "x"}]}),
        );
        assert_eq!(
            stored,
            Ok(()),
            "an image named by its hash takes a `do` as well"
        );
        assert!(
            serde_json::from_value::<Item>(
                json!({"id": "a", "content": {"kind": "text", "text": ""}, "do": {}})
            )
            .is_err()
        );
    }

    #[test]
    fn the_kind_may_come_after_its_fields() {
        let content: Content = serde_json::from_str(r#"{"text": "x", "kind": "text"}"#).unwrap();
        assert_eq!(content, Content::Text { text: "x".into() });
    }

    #[test]
    fn a_content_the_store_holds_is_named_by_its_hash_in_place_of_its_own_field() {
        let hash = ContentHash::of(b"the plan");
        for (content, wire) in [
            (
                Content::Stored {
                    kind: Kind::Text,
                    hash: hash.clone(),
                    alt: None,
                },
                json!({ "kind": "text", "hash": hash }),
            ),
            (
                Content::Stored {
                    kind: Kind::Image,
                    hash: hash.clone(),
                    alt: Some("a red patch".into()),
                },
                json!({ "kind": "image", "hash": hash, "alt": "a red patch" }),
            ),
            (
                Content::Stored {
                    kind: Kind::Table,
                    hash: hash.clone(),
                    alt: None,
                },
                json!({ "kind": "table", "hash": hash }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&content).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<Content>(wire.clone()).unwrap(),
                content
            );
            assert_eq!(
                serde_json::from_str::<Content>(&wire.to_string()).unwrap(),
                content
            );
            assert!(
                content.check().is_ok(),
                "the canvas checks it from its store"
            );
            assert_eq!(content.stored().unwrap_err().code, Code::Internal);
        }
        let stored_alt = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("figure"),
            title: None,
            caption: None,
            content: Content::Stored {
                kind: Kind::Image,
                hash: hash.clone(),
                alt: Some("a".repeat(MAX_LABEL_BYTES + 1)),
            },
        };
        assert_eq!(stored_alt.check_labels().unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_hash_beside_the_content_it_stands_for_or_a_hash_that_is_none_is_refused() {
        let hash = ContentHash::of(b"x").to_string();
        for (wrong, reason) in [
            (
                json!({"kind": "text", "text": "x", "hash": hash}),
                "`text`, or `hash` in its place, not both",
            ),
            (
                json!({"kind": "image", "image": "iVBORw0KGgo=", "hash": hash}),
                "not both",
            ),
            (
                json!({"kind": "table", "columns": ["a"], "hash": hash}),
                "`columns` and `rows`, or `hash` in their place",
            ),
            (
                json!({"kind": "table", "rows": [], "hash": hash}),
                "not both",
            ),
            (json!({"kind": "text", "hash": "5e1f"}), "32 lowercase"),
            (
                json!({"kind": "text", "hash": hash, "alt": "y"}),
                "no `alt`",
            ),
            (json!({"kind": "markdown"}), "needs `markdown`, or `hash`"),
            (
                json!({"kind": "table"}),
                "needs `columns` and `rows`, or `hash`",
            ),
        ] {
            let error = serde_json::from_value::<Content>(wrong.clone()).unwrap_err();
            assert!(error.to_string().contains(reason), "{wrong}: {error}");
        }
    }

    #[test]
    fn a_stored_table_reads_with_its_caps_and_checks_and_anything_else_does_not() {
        let table = Content::Table {
            columns: vec!["build".into()],
            rows: vec![vec![Cell::Text("0.26.2".into())], vec![Cell::Empty]],
        };
        let kept = table.stored().unwrap();

        let read = read_table(&kept).unwrap();

        let Content::Table { columns, rows } = table else {
            unreachable!()
        };
        assert_eq!(read, StoredTable { columns, rows });
        for (bytes, code, reason) in [
            (
                &b"build,seconds\n0.26.2,41\n"[..],
                Code::BadContent,
                "not a table",
            ),
            (
                &br#"{"columns": ["a", "b"], "rows": [[1]]}"#[..],
                Code::BadContent,
                "row 1 has 1 cells",
            ),
            (
                &br#"{"columns": [], "rows": []}"#[..],
                Code::BadContent,
                "no columns",
            ),
            (&br#"{"columns": ["a"]}"#[..], Code::BadContent, "rows"),
            (
                &br#"{"columns": ["a"], "rows": [], "colour": 1}"#[..],
                Code::BadContent,
                "colour",
            ),
        ] {
            let failure = read_table(bytes).unwrap_err();
            assert_eq!(failure.code, code, "{}", failure.message);
            assert!(failure.message.contains(reason), "{}", failure.message);
        }
        let empty_rows = format!(
            r#"{{"columns": ["n"], "rows": [{}]}}"#,
            vec!["[]"; MAX_TABLE_CELLS + 1].join(",")
        );
        assert_eq!(
            read_table(empty_rows.as_bytes()).unwrap_err().code,
            Code::TooLarge
        );
    }

    #[test]
    fn every_kind_is_named_as_content_names_it() {
        let names: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
        assert_eq!(names, Content::KINDS);
        for kind in Kind::ALL {
            assert_eq!(Kind::named(kind.name()), Some(kind));
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.name());
        }
        assert_eq!(Kind::named("video"), None);
    }

    #[test]
    fn a_picture_and_a_sound_may_be_put_in_parts_and_every_other_kind_keeps_to_one_contents_cap() {
        let parted: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| kind.most_bytes() == crate::MAX_PARTED_BYTES)
            .collect();
        assert_eq!(parted, [Kind::Image, Kind::Sound]);
        for kind in Kind::ALL.into_iter().filter(|kind| !parted.contains(kind)) {
            assert_eq!(kind.most_bytes(), MAX_CONTENT_BYTES as u64, "{kind:?}");
        }
    }

    #[test]
    fn whole_numbers_within_64_bits_are_exact_and_others_become_floats() {
        for (written, read_back) in [
            ("12345678901234567890", "12345678901234567890"),
            ("-9223372036854775808", "-9223372036854775808"),
            ("1.50", "1.5"),
            ("1e3", "1000.0"),
            ("123456789012345678901234567890", "1.2345678901234568e+29"),
        ] {
            let cell: Cell = serde_json::from_str(written).unwrap();
            assert_eq!(
                serde_json::to_string(&cell).unwrap(),
                read_back,
                "{written}"
            );
        }
    }

    /// Written as strings, since the order of the keys decides which of two faults is named first: a field no kind
    /// has is refused where it stands, before a kind that comes after it is read.
    #[test]
    fn an_unknown_kind_a_field_of_another_kind_or_a_missing_field_is_refused_with_the_reason() {
        for (wrong, reason) in [
            (
                r#"{"id": "a", "content": {"kind": "video", "file": "x"}}"#,
                "video",
            ),
            (
                r#"{"id": "a", "content": {"file": "x", "kind": "video"}}"#,
                "`file`",
            ),
            (
                r#"{"id": "a", "content": {"kind": "text", "text": "x", "colour": "red"}}"#,
                "colour",
            ),
            (
                r#"{"id": "a", "content": {"kind": "text", "text": "x", "alt": "y"}}"#,
                "no `alt`",
            ),
            (
                r#"{"id": "a", "content": {"kind": "table", "columns": ["a"]}}"#,
                "needs `rows`",
            ),
            (r#"{"id": "a", "content": {"text": "x"}}"#, "kind"),
            (
                r#"{"id": "a", "titel": "typo", "content": {"kind": "text", "text": "x"}}"#,
                "titel",
            ),
            (
                r#"{"id": "a/b", "content": {"kind": "text", "text": "x"}}"#,
                "not '/'",
            ),
            (
                r#"{"id": "a", "content": {"kind": "table", "columns": ["a"], "rows": [[[1]]]}}"#,
                "cell",
            ),
        ] {
            let error = serde_json::from_str::<Item>(wrong).unwrap_err();
            assert!(error.to_string().contains(reason), "{wrong}: {error}");
        }
    }

    #[test]
    fn a_table_past_its_caps_stops_reading_where_it_passes_them() {
        let columns: Vec<String> = (0..=MAX_TABLE_COLUMNS).map(|n| format!("c{n}")).collect();
        let wide = json!({ "kind": "table", "columns": columns, "rows": [] });
        let error = serde_json::from_value::<Content>(wide).unwrap_err();
        assert!(error.to_string().contains("at most"), "{error}");

        // Rows of one cell each: two units of the budget a row.
        let fits = "[0],".repeat(MAX_TABLE_CELLS / 2);
        let fits = format!(
            r#"{{"kind": "table", "columns": ["n"], "rows": [{}]}}"#,
            fits.trim_end_matches(',')
        );
        assert!(serde_json::from_str::<Content>(&fits).is_ok());
        let past = "[0],".repeat(MAX_TABLE_CELLS / 2 + 1);
        let past = format!(
            r#"{{"kind": "table", "columns": ["n"], "rows": [{}]}}"#,
            past.trim_end_matches(',')
        );
        let error = serde_json::from_str::<Content>(&past).unwrap_err();
        assert!(error.to_string().contains("cells"), "{error}");

        // Empty rows count too, so a flood of them stops as well.
        let empty = "[],".repeat(MAX_TABLE_CELLS + 1);
        let empty = format!(
            r#"{{"kind": "table", "columns": ["n"], "rows": [{}]}}"#,
            empty.trim_end_matches(',')
        );
        assert!(serde_json::from_str::<Content>(&empty).is_err());
    }

    #[test]
    fn only_png_and_jpeg_are_images_the_canvas_reads() {
        assert_eq!(ImageFormat::sniff(PNG), Some(ImageFormat::Png));
        assert_eq!(
            ImageFormat::sniff(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(ImageFormat::Jpeg)
        );
        for other in [&b"GIF89a"[..], b"<svg", b"", b"\x89PN"] {
            assert_eq!(ImageFormat::sniff(other), None);
        }
        let gif = Content::Image {
            image: Bytes(b"GIF89a".to_vec()),
            alt: None,
        };
        assert_eq!(gif.check().unwrap_err().code, Code::BadContent);
        let png = Content::Image {
            image: Bytes(PNG.to_vec()),
            alt: None,
        };
        assert!(png.check().is_ok());
    }

    #[test]
    fn content_is_kept_as_its_bytes_and_a_table_as_the_json_of_its_columns_and_rows() {
        let text = Content::Text {
            text: "the plan".into(),
        };
        let png = Content::Image {
            image: Bytes(PNG.to_vec()),
            alt: Some("a figure".into()),
        };
        let table = Content::Table {
            columns: vec!["build".into(), "seconds".into()],
            rows: vec![vec![Cell::Text("0.26.2".into()), Cell::Number(41.into())]],
        };

        let kept = table.stored().unwrap();

        assert_eq!(text.stored().unwrap().as_ref(), b"the plan");
        assert_eq!(
            png.stored().unwrap().as_ref(),
            PNG,
            "the file alone, without its alt"
        );
        assert_eq!(
            std::str::from_utf8(&kept).unwrap(),
            r#"{"columns":["build","seconds"],"rows":[["0.26.2",41]]}"#
        );
        let read: StoredTable = serde_json::from_slice(&kept).unwrap();
        let Content::Table { columns, rows } = table else {
            unreachable!()
        };
        assert_eq!(read, StoredTable { columns, rows });
    }

    #[test]
    fn a_table_whose_rows_and_columns_disagree_is_refused_with_the_row() {
        let ragged = Content::Table {
            columns: vec!["a".into(), "b".into()],
            rows: vec![vec![Cell::Empty, Cell::Empty], vec![Cell::Empty]],
        };
        let failure = ragged.check().unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains("row 2 has 1 cells"),
            "{}",
            failure.message
        );
        let no_columns = Content::Table {
            columns: vec![],
            rows: vec![],
        };
        assert_eq!(no_columns.check().unwrap_err().code, Code::BadContent);
    }

    #[test]
    fn content_past_the_cap_is_refused_as_too_large_column_names_included() {
        let text = Content::Text {
            text: "x".repeat(MAX_CONTENT_BYTES + 1),
        };
        assert_eq!(text.check().unwrap_err().code, Code::TooLarge);
        assert!(
            Content::Text {
                text: "x".repeat(MAX_CONTENT_BYTES)
            }
            .check()
            .is_ok()
        );
        let long_name = Content::Table {
            columns: vec!["x".repeat(MAX_CONTENT_BYTES)],
            rows: vec![],
        };
        assert_eq!(long_name.check().unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_title_caption_or_alt_past_its_cap_is_refused_and_one_at_the_cap_is_not() {
        let item = |title: usize, caption: usize, alt: usize| Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new("figure").unwrap(),
            title: Some("t".repeat(title)),
            caption: Some("c".repeat(caption)),
            content: Content::Image {
                image: Bytes(b"\x89PNG\r\n\x1a\n".to_vec()),
                alt: Some("a".repeat(alt)),
            },
        };
        let most = MAX_LABEL_BYTES;

        let at_the_cap = item(most, most, most).check_labels();
        let refused: Vec<Failure> = [
            item(most + 1, 0, 0),
            item(0, most + 1, 0),
            item(0, 0, most + 1),
        ]
        .iter()
        .map(|item| item.check_labels().unwrap_err())
        .collect();

        assert!(at_the_cap.is_ok());
        for (failure, what) in refused.iter().zip(["title", "caption", "alt"]) {
            assert_eq!(failure.code, Code::TooLarge);
            assert!(
                failure.message.starts_with(&format!("the {what} holds")),
                "{}",
                failure.message
            );
        }
        assert!(
            check_label("title", &"é".repeat(most / 2)).is_ok(),
            "counted in bytes"
        );
        assert!(check_label("title", &"é".repeat(most / 2 + 1)).is_err());
    }

    #[test]
    fn every_kind_is_listed() {
        let samples = [
            Content::Text {
                text: String::new(),
            },
            Content::Markdown {
                markdown: String::new(),
            },
            Content::Image {
                image: Bytes::default(),
                alt: None,
            },
            Content::Table {
                columns: vec![],
                rows: vec![],
            },
            Content::Styled { spans: vec![] },
            Content::Code(CodeView::default()),
            Content::Draw(Drawing {
                view: [0.0, 0.0, 1.0, 1.0],
                size: None,
                shapes: vec![],
            }),
            Content::Sound(Sound {
                source: SoundSource::Tone(Tone {
                    shape: crate::sound::ToneShape::Click,
                    hz: None,
                    secs: None,
                }),
                label: None,
                looped: false,
                volume: None,
            }),
            Content::Scene(
                serde_json::from_value(
                    json!({"nodes": [{"model": ContentHash::of(b"model").as_str()}]}),
                )
                .unwrap(),
            ),
            Content::Feed(Feed { chat: true }),
        ]
        .into_iter()
        .chain(
            [
                json!({"kind": "button", "label": "Go", "value": "n"}),
                json!({"kind": "toggle", "value": "on"}),
                json!({"kind": "choice", "value": "k", "options": ["A"]}),
                json!({"kind": "slider", "value": "v", "min": 0, "max": 1}),
                json!({"kind": "number", "value": "v"}),
                json!({"kind": "field", "value": "t"}),
                json!({"kind": "transport", "clock": "c"}),
            ]
            .map(|wire| serde_json::from_value::<Content>(wire).unwrap()),
        )
        .collect::<Vec<_>>();
        let kinds: Vec<&str> = samples.iter().map(Content::kind).collect();
        assert_eq!(kinds, Content::KINDS);
        for sample in samples {
            assert_eq!(
                serde_json::to_value(&sample).unwrap()["kind"],
                sample.kind()
            );
        }
    }

    #[test]
    fn a_held_item_is_described_rather_than_carried() {
        for (content, wire) in [
            (
                HeldContent::Text {
                    hash: "5e1f".into(),
                    size: 42,
                },
                json!({ "kind": "text", "hash": "5e1f", "size": 42 }),
            ),
            (
                HeldContent::Image {
                    hash: "9f2c".into(),
                    format: ImageFormat::Png,
                    size: 48213,
                    width: 1280,
                    height: 800,
                    alt: None,
                },
                json!({ "kind": "image", "hash": "9f2c", "format": "png", "size": 48213, "width": 1280, "height": 800 }),
            ),
            (
                HeldContent::Table {
                    hash: "77ab".into(),
                    size: 96,
                    columns: vec!["build".into(), "seconds".into()],
                    rows: 2,
                },
                json!({ "kind": "table", "hash": "77ab", "size": 96, "columns": ["build", "seconds"], "rows": 2 }),
            ),
            (
                HeldContent::Styled {
                    links: Vec::new(),
                    hash: "31cd".into(),
                    size: 40,
                    spans: 3,
                },
                json!({ "kind": "styled", "hash": "31cd", "size": 40, "spans": 3 }),
            ),
            (
                HeldContent::Code {
                    hash: "8e01".into(),
                    size: 120,
                    lines: 7,
                    diff: false,
                },
                json!({ "kind": "code", "hash": "8e01", "size": 120, "lines": 7, "diff": false }),
            ),
            (
                HeldContent::Draw {
                    hash: "5a5a".into(),
                    size: 310,
                    shapes: 12,
                    view: [0.0, 0.0, 100.0, 120.0],
                    drawn: Some([200.0, 240.0]),
                },
                json!({ "kind": "draw", "hash": "5a5a", "size": 310, "shapes": 12, "view": [0.0, 0.0, 100.0, 120.0], "drawn": [200.0, 240.0] }),
            ),
        ] {
            let held = HeldItem {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("a"),
                title: None,
                caption: None,
                content,
            };
            let wire = json!({ "id": "a", "content": wire });
            assert_eq!(serde_json::to_value(&held).unwrap(), wire);
            assert_eq!(serde_json::from_value::<HeldItem>(wire).unwrap(), held);
        }
    }

    /// An image item with `marks`, read from its wire form.
    fn marked(marks: serde_json::Value) -> Item {
        serde_json::from_value(json!({
            "id": "photo",
            "marks": marks,
            "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}
        }))
        .unwrap()
    }

    #[test]
    fn a_mark_and_marks_read_back_as_written_and_none_are_written_as_none() {
        let wire = json!({
            "id": "photo",
            "title": "After",
            "mark": true,
            "marks": [{"at": [120.0, 80.0], "size": [64.0, 48.0], "label": "the crack"}, {"at": [410.5, 96.0]}],
            "content": {"kind": "image", "image": "iVBORw0KGgo="}
        });
        let item: Item = serde_json::from_value(wire.clone()).unwrap();
        assert!(item.mark);
        assert_eq!(
            item.marks,
            [
                Mark {
                    at: [120.0, 80.0],
                    size: Some([64.0, 48.0]),
                    label: Some("the crack".into()),
                },
                Mark {
                    at: [410.5, 96.0],
                    size: None,
                    label: None,
                },
            ]
        );
        round_trip(&item, wire);
        assert_eq!(item.check_marks(), Ok(()));
        // False, and no marks, are as good as none, and are written as none.
        let plain: Item = serde_json::from_value(json!({
            "id": "photo", "mark": false, "marks": [], "content": {"kind": "text", "text": "a"}
        }))
        .unwrap();
        assert!(!plain.mark && plain.marks.is_empty());
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            json!({"id": "photo", "content": {"kind": "text", "text": "a"}})
        );
        assert_eq!(plain.check_marks(), Ok(()));
        // A held item keeps them as they were put.
        let held: HeldItem = serde_json::from_value(json!({
            "id": "photo", "mark": true, "marks": [{"at": [1, 2]}],
            "content": {"kind": "image", "hash": "9f2c", "format": "png", "size": 3, "width": 4, "height": 5}
        }))
        .unwrap();
        assert!(held.mark);
        assert_eq!(held.marks[0].at, [1.0, 2.0]);
        // A mark of another shape does not read: `at` of one number, a key it does not have, or no `at`.
        for wrong in [
            json!([{"at": [1]}]),
            json!([{"at": [1, 2], "colour": "red"}]),
            json!([{"size": [1, 2]}]),
            json!({"at": [1, 2]}),
        ] {
            let read = serde_json::from_value::<Item>(json!({
                "id": "photo", "marks": wrong, "content": {"kind": "image", "image": ""}
            }));
            assert!(read.is_err(), "{wrong} reads");
        }
        assert!(
            serde_json::from_value::<Item>(json!({
                "id": "photo", "mark": "yes", "content": {"kind": "image", "image": ""}
            }))
            .is_err()
        );
    }

    #[test]
    fn marks_on_an_item_that_is_no_image_are_bad_content() {
        let mut text = marked(json!([{"at": [1, 2]}]));
        text.content = Content::Text { text: "a".into() };
        let failure = text.check_marks().unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "a text takes no `marks`: they are regions of an image, in its pixels"
        );
        let mut stored_table = text.clone();
        stored_table.content = Content::Stored {
            kind: Kind::Table,
            hash: "0e7d91c4b2f35a6819e2d3c4b5a69788".parse().unwrap(),
            alt: None,
        };
        assert_eq!(
            stored_table.check_marks().unwrap_err().code,
            Code::BadContent
        );
        // An image's, carried or named by its hash, are no problem.
        assert_eq!(marked(json!([{"at": [1, 2]}])).check_marks(), Ok(()));
        let mut carried = marked(json!([{"at": [1, 2]}]));
        carried.content = Content::Image {
            image: Bytes(PNG.to_vec()),
            alt: None,
        };
        assert_eq!(carried.check_marks(), Ok(()));
        assert_eq!(check_marks_kind("button", &[]), Ok(()));
    }

    #[test]
    fn a_marks_at_that_is_not_two_numbers_of_at_least_0_is_bad_content_at_its_place() {
        let item = marked(json!([{"at": [0, 0]}, {"at": [3, -1], "size": [2, 2]}]));
        let failure = item.check_marks().unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "`marks[1]` gives `at` as [3.0, -1.0], and `at` is two numbers of at least 0"
        );
        let past = Mark {
            at: [f64::INFINITY, 0.0],
            size: None,
            label: None,
        };
        assert_eq!(past.check("marks[0]").unwrap_err().code, Code::BadContent);
        // Past the image's edge is no problem: what of it is on the image shows.
        assert_eq!(
            marked(json!([{"at": [1e9, 0], "size": [1, 1]}])).check_marks(),
            Ok(())
        );
    }

    #[test]
    fn a_marks_size_that_is_not_a_positive_number_a_side_is_bad_content_at_its_place() {
        for size in [json!([0, 2]), json!([2, -3]), json!([-0.5, -0.5])] {
            let item = marked(
                json!([{"at": [1, 1], "size": [1, 1]}, {"at": [1, 1]}, {"at": [1, 1], "size": size}]),
            );
            let failure = item.check_marks().unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{size}");
            assert!(
                failure.message.starts_with("`marks[2]` gives `size` as ["),
                "{}",
                failure.message
            );
            assert!(
                failure
                    .message
                    .ends_with("and `size` is two numbers above 0")
            );
        }
        assert_eq!(
            marked(json!([{"at": [0, 0], "size": [0.25, 1e6]}])).check_marks(),
            Ok(())
        );
    }

    #[test]
    fn more_marks_than_the_cap_are_too_large_and_as_many_as_it_are_not() {
        let marks = |count: usize| json!(vec![json!({"at": [1, 1]}); count]);
        assert_eq!(marked(marks(MAX_MARKS)).check_marks(), Ok(()));
        let failure = marked(marks(MAX_MARKS + 1)).check_marks().unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert_eq!(
            failure.message,
            "the item has 101 marks, past the cap of 100"
        );
        // The cap first, before any mark of so many is looked at.
        let mut many = marked(marks(MAX_MARKS + 1));
        many.marks[0].at = [-1.0, 0.0];
        assert_eq!(many.check_marks().unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_marks_words_past_the_cap_are_too_large_as_a_titles_are() {
        let words = |bytes: usize| {
            marked(json!([{"at": [0, 0]}, {"at": [1, 1], "label": "w".repeat(bytes)}]))
        };
        assert_eq!(words(MAX_LABEL_BYTES).check_marks(), Ok(()));
        let failure = words(MAX_LABEL_BYTES + 1).check_marks().unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert_eq!(
            failure.message,
            "the label of `marks[1]` holds 4097 bytes, past the cap of 4096"
        );
    }

    #[test]
    fn a_boards_marks_past_their_cap_together_are_told_at_the_item_that_takes_them_past_it() {
        let ring = || Mark {
            at: [1.0, 1.0],
            size: None,
            label: None,
        };
        let marks = |count: usize| vec![ring(); count];
        let ids: Vec<Id> = (0..12).map(|number| id(&format!("i{number}"))).collect();
        // Ten images of 100 marks: the board at its cap.
        let full: Vec<Vec<Mark>> = (0..10).map(|_| marks(MAX_MARKS)).collect();
        let at = |lists: &[Vec<Mark>]| {
            board_marks_problem(
                lists
                    .iter()
                    .enumerate()
                    .map(|(index, list)| (index * 2, &ids[index], list.as_slice())),
            )
        };
        assert_eq!(at(&full), None, "as many as the cap are not too many");

        // One mark more, after an item with none: told at the item that brings it, at its place in the document.
        let mut more = full.clone();
        more.push(Vec::new());
        more.push(marks(1));
        let problem = at(&more).unwrap();
        assert_eq!(
            (problem.at.as_str(), problem.item.as_ref(), problem.code),
            ("items[22].marks", Some(&ids[11]), Code::TooLarge)
        );
        assert_eq!(
            problem.message,
            "the board's images hold 1001 marks together, past the 1000 a board's images hold, and this item, \
             with 1, takes them past it"
        );
        assert!(problem.hint.contains("`marks` null"), "{}", problem.hint);

        // Counted after those held elsewhere: only an item that has marks is told, so that none that brings no
        // marks is refused, and a board past the cap already can have its marks taken away.
        assert_eq!(past_board_marks(MAX_BOARD_MARKS + 5, &[0, 0]), None);
        assert_eq!(past_board_marks(MAX_BOARD_MARKS + 5, &[]), None);
        let (past, failure) = past_board_marks(MAX_BOARD_MARKS - 1, &[0, 1, 0, 2]).unwrap();
        assert_eq!((past, failure.code), (3, Code::TooLarge));
        assert!(
            failure
                .message
                .starts_with("the board's images hold 1002 marks")
        );
        assert_eq!(past_board_marks(MAX_BOARD_MARKS - 1, &[0, 1, 0]), None);
    }

    #[test]
    fn a_feed_reads_and_writes_chat_and_holds_no_content_do_marks_or_live_content() {
        let feed = |wire: serde_json::Value| serde_json::from_value::<Item>(wire);
        let chat =
            feed(json!({"id": "chat", "title": "Chat", "content": {"kind": "feed", "chat": true}}))
                .unwrap();
        assert_eq!(chat.content, Content::Feed(Feed { chat: true }));
        assert_eq!(chat.content.kind(), "feed");
        assert_eq!(
            serde_json::to_value(&chat).unwrap(),
            json!({"id": "chat", "title": "Chat", "content": {"kind": "feed", "chat": true}})
        );
        let quiet = feed(json!({"id": "log", "content": {"kind": "feed", "chat": false}})).unwrap();
        assert_eq!(quiet.content, Content::Feed(Feed { chat: false }));
        assert_eq!(
            serde_json::to_value(&quiet).unwrap(),
            json!({"id": "log", "content": {"kind": "feed"}}),
            "`chat` false is written as none"
        );
        assert_eq!(
            feed(json!({"id": "log", "content": {"kind": "feed"}})).unwrap(),
            quiet
        );
        assert_eq!(chat.content.check(), Ok(()));
        assert_eq!(chat.content.stored().unwrap_err().code, Code::Internal);
        assert_eq!(Kind::named("feed"), Some(Kind::Feed));
        assert!(!Kind::Feed.is_control());

        // Unknown fields, a hash, a control's field and a `chat` that is no boolean do not read.
        for (wire, said) in [
            (
                json!({"kind": "feed", "chat": true, "text": "hi"}),
                "a feed item has no `text`; its fields are chat",
            ),
            (
                json!({"kind": "feed", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}),
                "has no `hash`",
            ),
            (
                json!({"kind": "feed", "value": "line"}),
                "a feed item has no `value`",
            ),
            (json!({"kind": "feed", "chat": "yes"}), "invalid type"),
            (
                json!({"kind": "feed", "entries": 3}),
                "unknown field `entries`",
            ),
            (
                json!({"kind": "field", "value": "line", "chat": true}),
                "a field item has no `chat`",
            ),
            (
                json!({"kind": "text", "text": "a", "chat": true}),
                "a text item has no `chat`",
            ),
        ] {
            let error = serde_json::from_value::<Content>(wire.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(said), "{wire}: {error}");
        }
        // No `do`, no `marks`, and no live property of its content's own.
        let mut doing = chat.clone();
        doing.actions = vec![serde_json::from_value(json!({"send": "said"})).unwrap()];
        let failure = doing.check_do().unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains("a feed takes no `do`"),
            "{failure:?}"
        );
        let mut marked = chat.clone();
        marked.marks = vec![Mark {
            at: [1.0, 1.0],
            size: None,
            label: None,
        }];
        assert_eq!(marked.check_marks().unwrap_err().code, Code::BadContent);
        let mut lived = chat.clone();
        lived.live = serde_json::from_value(json!({"text": "x"})).unwrap();
        assert_eq!(lived.check_live().unwrap_err().code, Code::BadContent);
        lived.live =
            serde_json::from_value(json!({"shown": true, "title": "T", "mark": true})).unwrap();
        assert_eq!(lived.check_live(), Ok(()));

        // As held: as it was put, and `entries` only in an answer.
        for (held, wire) in [
            (
                HeldContent::Feed {
                    chat: true,
                    entries: None,
                },
                json!({"kind": "feed", "chat": true}),
            ),
            (
                HeldContent::Feed {
                    chat: false,
                    entries: Some(3),
                },
                json!({"kind": "feed", "entries": 3}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&held).unwrap(), wire);
            assert_eq!(serde_json::from_value::<HeldContent>(wire).unwrap(), held);
            assert_eq!(held.kind(), "feed");
        }
    }

    #[test]
    fn a_held_item_of_every_kind_is_put_again_as_it_was_put_and_a_held_content_by_its_hash_alone() {
        let hash = "4a7d1ed414474e40c3b2a19f0e5d6c7b";
        // Each content as `board_get` answers it, and as it is put again.
        let cases = [
            (
                json!({"kind": "text", "hash": hash, "size": 5}),
                json!({"kind": "text", "hash": hash}),
            ),
            (
                json!({"kind": "markdown", "hash": hash, "size": 36}),
                json!({"kind": "markdown", "hash": hash}),
            ),
            (
                json!({"kind": "image", "hash": hash, "format": "png", "size": 48213, "width": 1280,
                       "height": 800, "alt": "the old hair"}),
                json!({"kind": "image", "hash": hash, "alt": "the old hair"}),
            ),
            (
                json!({"kind": "table", "hash": hash, "size": 40, "columns": ["a", "b"], "rows": 2}),
                json!({"kind": "table", "hash": hash}),
            ),
            (
                json!({"kind": "styled", "hash": hash, "size": 30, "spans": 2, "links": ["next"]}),
                json!({"kind": "styled", "hash": hash}),
            ),
            (
                json!({"kind": "code", "hash": hash, "size": 90, "lines": 3, "diff": true}),
                json!({"kind": "code", "hash": hash}),
            ),
            (
                json!({"kind": "draw", "hash": hash, "size": 70, "shapes": 2, "view": [0, 0, 100, 50],
                       "drawn": [200, 100]}),
                json!({"kind": "draw", "hash": hash}),
            ),
            (
                json!({"kind": "sound", "hash": hash, "size": 1000, "format": "wav", "secs": 0.25,
                       "rate": 8000, "channels": 1, "label": "The take", "loop": true, "volume": 0.5}),
                json!({"kind": "sound", "hash": hash, "label": "The take", "loop": true, "volume": 0.5}),
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": 0.5}, "secs": 0.5,
                       "label": "A"}),
                json!({"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": 0.5}, "label": "A"}),
            ),
            (
                json!({"kind": "scene", "nodes": [{"box": [1, 1, 1], "id": "crate"}], "size": [320, 200],
                       "background": "#102030", "ground": false, "ambient": 0.5, "orbit": true, "models": {},
                       "bounds": [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]}),
                json!({"kind": "scene", "nodes": [{"box": [1, 1, 1], "id": "crate"}], "size": [320, 200],
                       "background": "#102030", "ground": false, "ambient": 0.5, "orbit": true}),
            ),
            (
                json!({"kind": "feed", "chat": true, "entries": 4}),
                json!({"kind": "feed", "chat": true}),
            ),
            (
                json!({"kind": "slider", "value": "bpm", "min": 40, "max": 200, "label": "Tempo"}),
                json!({"kind": "slider", "value": "bpm", "min": 40, "max": 200, "label": "Tempo"}),
            ),
        ];
        for (held, put) in cases {
            let what = put.to_string();
            let item = |content: serde_json::Value| json!({"id": "a", "title": "As put", "caption": "kept", "mark": true, "content": content});
            let held: HeldItem = serde_json::from_value(item(held)).expect(&what);
            let again = held.into_put().expect(&what);
            let wire = serde_json::to_value(&again).unwrap();
            assert_eq!(
                serde_json::from_value::<Item>(wire.clone()).expect(&what),
                again,
                "the item reads back as it is written: {what}"
            );
            // Numbers compare as written only when written alike, so a content with a number of its own is compared
            // as read; one named by its hash is written exactly as it is put, without its size and facts.
            if put.get("hash").is_some() {
                assert_eq!(wire["content"], put, "{what}");
            }
            assert_eq!(
                serde_json::from_value::<Item>(item(put)).expect(&what),
                again,
                "{what}"
            );
        }

        let refused = |content: serde_json::Value| {
            let held: HeldItem =
                serde_json::from_value(json!({"id": "a", "content": content})).unwrap();
            held.into_put().unwrap_err().code
        };
        assert_eq!(
            refused(json!({"kind": "markdown", "hash": "not a hash", "size": 3})),
            Code::Internal
        );
        assert_eq!(
            refused(
                json!({"kind": "sound", "hash": hash, "tone": {"shape": "click"}, "secs": 0.1})
            ),
            Code::Internal
        );
        assert_eq!(
            refused(json!({"kind": "sound", "secs": 0.1})),
            Code::Internal
        );
    }
}
