//! Layouts: how a board arranges its items.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::expression::{live_failure, node_failure};
use crate::{
    Code, Failure, Id, Live, MAX_LAYOUT_DEPTH, MAX_LAYOUT_NODES, MAX_SMALL_LINE_BYTES, Problem,
    StateType,
};

/// One node of a board's layout: a row, a column, pages, a scrolling region, layers or an item, with its weight, and
/// what else it may carry: an id, and for a child of layers a place of its own.
///
/// On the wire a node is an object with exactly one of `row`, `column`, `pages`, `scroll`, `layers` or `item`, and
/// optionally a `weight`, an `id` and `live`, whose `shown` hides the node and every item in it while it is false; a
/// `pages` node names its value in `page`, and may give the `size` its page is laid out at in the full view, and a
/// child of `layers` may give `at` and `size`:
///
/// ```json
/// {"row": [{"item": "before"}, {"item": "after"}]}
/// {"column": [{"item": "intro"}, {"row": [{"item": "a", "weight": 2}, {"item": "b"}]}]}
/// {"pages": [{"item": "one"}, {"item": "two"}], "page": "slide", "id": "deck"}
/// {"pages": [{"item": "one"}, {"item": "two"}], "page": "slide", "size": [1280, 720]}
/// {"column": [{"item": "head"}, {"scroll": {"column": [{"item": "feed"}]}}, {"item": "foot"}]}
/// {"layers": [{"item": "map"}, {"item": "pin", "at": [120, 40], "size": [24, 24]}]}
/// {"row": [{"item": "tools"}], "live": {"shown": {"value": "editing"}}}
/// ```
///
/// A weight is the node's share of its row's width against its siblings' weights; 1 when it is not given. In a
/// column, each node takes the height its content needs, one under another, as a board scrolls and so has no height
/// to share; a column keeps its nodes' weights for when it has one. A board whose layout holds a `scroll` node gives
/// its layout's root the window's height when the root takes it: a column with a height gives the nodes in it that
/// hold a `scroll` node the height the others leave, by weight, and a row with a height gives it to each of its
/// nodes. The board scrolls as a whole when what it shows is taller than the window. Items the layout does not name
/// follow below it, in the order they were put. A board without a layout shows its items in one column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "NodeWire", into = "NodeWire")]
pub struct Node {
    /// The node's share of its parent, against its siblings.
    pub weight: f64,
    /// Its name among the layout's node ids, apart from the board's item ids, for live properties and tracks to
    /// reach it; none when not given.
    pub id: Option<Id>,
    /// For a child of layers: where its top left corner goes, `[x, y]` in points from the top left of the layers'
    /// place; none for a node that fills the place.
    pub at: Option<[f64; 2]>,
    /// For a child of layers: its width and height in points; none for its content's size, or the place's when it
    /// has no `at` either. For a `pages` node elsewhere, since 0.1.0 (canvas #52): the size its page is laid out at
    /// in the full view, which scales it to fit the window, each side from [`Node::LEAST_PAGE_POINTS`] to
    /// [`Node::MOST_PAGE_POINTS`]; the normal view lays the page out as it lays out any node.
    pub size: Option<[f64; 2]>,
    /// Its live properties, `live` on the wire: `shown` alone, which hides the node, and every item in it, while it
    /// is false, so that it takes no room ([`Live`]). None when not given.
    pub live: Live,
    /// What the node is.
    pub part: Part,
}

/// What a layout [`Node`] is.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Nodes side by side, left to right.
    Row(Vec<Node>),
    /// Nodes one above the other, top to bottom.
    Column(Vec<Node>),
    /// The item of this id.
    Item(Id),
    /// Nodes of which one shows at a time: the one whose index, from 0, the number `page` of the board's state
    /// holds ([`Part::shown_page`]).
    Pages {
        /// The pages, in their order.
        pages: Vec<Node>,
        /// The name of the number of the board's state that says which page shows.
        page: Id,
    },
    /// A region whose node scrolls inside it.
    Scroll(Box<Node>),
    /// Nodes drawn over one another in one place, each later one over those before it, the place as large as the
    /// largest of them.
    Layers(Vec<Node>),
}

impl Part {
    /// The keys that name a part on the wire, of which a node gives exactly one.
    pub const NAMES: [&'static str; 6] = ["row", "column", "item", "pages", "scroll", "layers"];

    /// Its key on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Row(_) => "row",
            Self::Column(_) => "column",
            Self::Item(_) => "item",
            Self::Pages { .. } => "pages",
            Self::Scroll(_) => "scroll",
            Self::Layers(_) => "layers",
        }
    }

    /// Which of `pages` pages shows when the value its `page` names is `value`, none for a value that is no number:
    /// the one of that index, from 0; the first for a value below 0 or none, the last for one past the end, and the
    /// page below for a fraction.
    pub fn shown_page(value: Option<f64>, pages: usize) -> usize {
        let last = pages.saturating_sub(1);
        match value {
            // `as` saturates: a value past what an index holds is past the end.
            Some(value) if value >= 1.0 => (value.floor() as usize).min(last),
            _ => 0,
        }
    }
}

impl Node {
    /// The most points an `at` or a `size` may give on either axis.
    pub const MOST_POINTS: f64 = 100_000.0;

    /// The fewest points a `pages` node's `size`, the size of its page in the full view, gives on either axis.
    pub const LEAST_PAGE_POINTS: f64 = 100.0;

    /// The most points a `pages` node's `size`, the size of its page in the full view, gives on either axis.
    pub const MOST_PAGE_POINTS: f64 = 10_000.0;

    /// A node of weight 1, with no id and no place of its own.
    pub fn new(part: Part) -> Self {
        Self {
            weight: 1.0,
            id: None,
            at: None,
            size: None,
            live: Live::default(),
            part,
        }
    }

    /// Its children: a row's, a column's, the pages, the layers, and the one node of a scrolling region; an item has
    /// none.
    pub fn children(&self) -> &[Node] {
        match &self.part {
            Part::Row(children)
            | Part::Column(children)
            | Part::Layers(children)
            | Part::Pages {
                pages: children, ..
            } => children,
            Part::Scroll(child) => std::slice::from_ref(&**child),
            Part::Item(_) => &[],
        }
    }

    /// The item ids the layout names, depth first, in the order they appear.
    pub fn items(&self) -> Vec<&Id> {
        let mut found = Vec::new();
        self.collect_items(&mut found);
        found
    }

    fn collect_items<'a>(&'a self, found: &mut Vec<&'a Id>) {
        match &self.part {
            Part::Item(id) => found.push(id),
            _ => {
                for child in self.children() {
                    child.collect_items(found);
                }
            }
        }
    }

    /// The names of the board's clocks the layout's nodes' `shown` read, depth first, with the place of the node that
    /// reads each, a name once for each place that names it.
    pub fn shown_clocks(&self) -> Vec<(String, &Id)> {
        let mut found = Vec::new();
        self.walk("layout", &mut |place, node| {
            if let Some(shown) = &node.live.shown {
                found.extend(
                    shown
                        .clocks()
                        .into_iter()
                        .map(|clock| (place.to_owned(), clock)),
                );
            }
        });
        found
    }

    /// The node of the id `id`, depth first; none when the layout gives no node that id (canvas #50: what a track or a
    /// transition names by `node`).
    pub fn with_id(&self, id: &Id) -> Option<&Node> {
        if self.id.as_ref() == Some(id) {
            return Some(self);
        }
        self.children().iter().find_map(|child| child.with_id(id))
    }

    /// Whether the layout holds a `scroll` node anywhere, which makes its board fill the window rather than scroll
    /// as a whole.
    pub fn has_scroll(&self) -> bool {
        matches!(self.part, Part::Scroll(_)) || self.children().iter().any(Self::has_scroll)
    }

    /// Each node of the layout, depth first, with its place: `layout` for the root, then the key of its parent's
    /// part and its index there, as `layout.column[1].pages[0]`, or `.scroll` for the node of a scrolling region.
    pub(crate) fn walk<'a>(&'a self, place: &str, found: &mut impl FnMut(&str, &'a Node)) {
        found(place, self);
        let name = self.part.name();
        match &self.part {
            Part::Scroll(child) => child.walk(&format!("{place}.scroll"), found),
            _ => {
                for (index, child) in self.children().iter().enumerate() {
                    child.walk(&format!("{place}.{name}[{index}]"), found);
                }
            }
        }
    }

    /// The names of the board's state the layout's `pages` nodes turn on, each once, with the place of the first
    /// `pages` node that names it, depth first.
    pub fn pages_names(&self) -> Vec<(String, &Id)> {
        let mut found: Vec<(String, &Id)> = Vec::new();
        let mut seen = HashSet::new();
        self.walk("layout", &mut |place, node| {
            if let Part::Pages { page, .. } = &node.part
                && seen.insert(page)
            {
                found.push((place.to_owned(), page));
            }
        });
        found
    }

    /// The names of the board's state the layout's `pages` nodes turn on, depth first, a name once for each `pages`
    /// node that names it: [`Node::pages_names`] without the places, which cost a text for each node to make.
    pub fn page_names(&self) -> Vec<&Id> {
        let mut found = Vec::new();
        self.collect_page_names(&mut found);
        found
    }

    fn collect_page_names<'a>(&'a self, found: &mut Vec<&'a Id>) {
        if let Part::Pages { page, .. } = &self.part {
            found.push(page);
        }
        for child in self.children() {
            child.collect_page_names(found);
        }
    }

    /// Whether every `pages` node of the layout turns on a number the board's state declares: `declared` gives the
    /// type of a name's starting value, `None` for a name the state does not declare. The first that does not is the
    /// failure ([`page_failure`]).
    pub fn check_pages(&self, declared: impl Fn(&Id) -> Option<StateType>) -> Result<(), Failure> {
        for (place, name) in self.pages_names() {
            if let Some(failure) = page_failure(&place, name, declared(name)) {
                return Err(failure);
            }
        }
        Ok(())
    }

    /// Whether a layout's JSON of `len` bytes is read at all where a call carries it beside content, as a
    /// `board_apply` does: it may hold as much as a whole call that carries no content, such as a `layout_set`, so
    /// that a layout costs no more to read there. A layout at its caps fits within it.
    pub fn check_text_len(len: usize) -> Result<(), Failure> {
        if len <= MAX_SMALL_LINE_BYTES {
            return Ok(());
        }
        Err(Failure::new(
            Code::TooLarge,
            format!(
                "the layout's JSON holds {len} bytes, past the {MAX_SMALL_LINE_BYTES} a layout may hold"
            ),
            "write it without the spaces between its parts, or lay out fewer items one by one: the rest follow \
             below the layout in the order they were put",
        ))
    }

    /// How many nodes the layout has: every node of it, its items among them.
    pub fn nodes(&self) -> usize {
        1 + self.children().iter().map(Self::nodes).sum::<usize>()
    }

    /// The first `pages` node of the layout that gives the size of its page, in the layout's order, depth first,
    /// the node itself first (canvas #52): the node the full view draws alone, its page laid out at that size and
    /// scaled to fit the window. A `pages` node in `layers` is placed by its `size`, and gives no page size.
    pub fn sized_pages(&self) -> Option<&Node> {
        self.sized_pages_in(false)
    }

    /// [`Node::sized_pages`] of the node, which is a child of layers when `in_layers` says so.
    fn sized_pages_in(&self, in_layers: bool) -> Option<&Node> {
        if !in_layers && self.size.is_some() && matches!(self.part, Part::Pages { .. }) {
            return Some(self);
        }
        let layers = matches!(self.part, Part::Layers(_));
        self.children()
            .iter()
            .find_map(|child| child.sized_pages_in(layers))
    }

    /// How deep the layout goes: its nodes from the outermost to an item, both counted, on the longest way down.
    pub fn depth(&self) -> usize {
        1 + self.children().iter().map(Self::depth).max().unwrap_or(0)
    }

    /// Whether the layout's shape holds: at most [`MAX_LAYOUT_NODES`] nodes and [`MAX_LAYOUT_DEPTH`] deep, no empty
    /// row, column, pages or layers, every weight a positive number, the weights of each row and column adding up to
    /// a number, `at` and `size` only on a child of layers, each within [`Node::MOST_POINTS`] and a size above 0, or
    /// a `size` on a `pages` node elsewhere, each side from [`Node::LEAST_PAGE_POINTS`] to
    /// [`Node::MOST_PAGE_POINTS`], a `live` of `shown` alone that keeps its own rules, no item named twice and no node
    /// id given twice. Whether every item it names is on the board, whether each `pages` node turns on a number its
    /// state declares ([`Node::check_pages`]), and whether each `shown` reads values it declares
    /// ([`Node::check_shown`]), the canvas checks against the board.
    pub fn check(&self) -> Result<(), Failure> {
        let nodes = self.nodes();
        if nodes > MAX_LAYOUT_NODES {
            return Err(Failure::new(
                Code::TooLarge,
                format!("the layout has {nodes} nodes, past the cap of {MAX_LAYOUT_NODES}"),
                "lay out fewer items one by one: put the rest on a board of their own, or let them follow below the \
                 layout in the order they were put",
            ));
        }
        let depth = self.depth();
        if depth > MAX_LAYOUT_DEPTH {
            return Err(bad_layout(format!(
                "the layout goes {depth} nodes deep, past the cap of {MAX_LAYOUT_DEPTH}"
            )));
        }
        self.check_node("layout", false)?;
        let mut seen = HashSet::new();
        if let Some(twice) = self.items().into_iter().find(|id| !seen.insert(*id)) {
            return Err(bad_layout(format!(
                "the layout names the item `{twice}` twice"
            )));
        }
        let mut ids: HashMap<&Id, String> = HashMap::new();
        let mut twice = None;
        self.walk("layout", &mut |place, node| {
            if let Some(id) = &node.id
                && twice.is_none()
            {
                match ids.get(id) {
                    Some(first) => twice = Some((id, first.clone(), place.to_owned())),
                    None => {
                        ids.insert(id, place.to_owned());
                    }
                }
            }
        });
        if let Some((id, first, second)) = twice {
            return Err(bad_layout_hinted(
                format!(
                    "the layout gives the node id `{id}` to the nodes at {first} and at {second}"
                ),
                "give each node id once in a layout: a node id names one node, apart from the board's item ids",
            ));
        }
        Ok(())
    }

    /// Checks the node at `place` and every node in it; `in_layers` says whether it is a child of layers, which
    /// alone may give `at` and `size`.
    fn check_node(&self, place: &str, in_layers: bool) -> Result<(), Failure> {
        if !(self.weight.is_finite() && self.weight > 0.0) {
            return Err(bad_layout(format!(
                "a weight of {} is not a positive number",
                self.weight
            )));
        }
        self.check_place(place, in_layers)?;
        self.check_live(place)?;
        let name = self.part.name();
        match &self.part {
            Part::Row(children) | Part::Column(children) if children.is_empty() => {
                return Err(bad_layout("the layout has an empty row or column".into()));
            }
            Part::Pages { pages, .. } if pages.is_empty() => {
                return Err(bad_layout_hinted(
                    format!("the pages node at {place} has no pages"),
                    "give a `pages` node at least one node, each a page of which one shows at a time",
                ));
            }
            Part::Layers(children) if children.is_empty() => {
                return Err(bad_layout_hinted(
                    format!("the layers node at {place} has no nodes"),
                    "give a `layers` node at least one node to draw in its place",
                ));
            }
            Part::Row(children) | Part::Column(children)
                if !children
                    .iter()
                    .map(|child| child.weight)
                    .sum::<f64>()
                    .is_finite() =>
            {
                return Err(bad_layout(
                    "the weights of one row or column add up to more than a number can hold".into(),
                ));
            }
            _ => {}
        }
        if let Part::Scroll(child) = &self.part {
            return child.check_node(&format!("{place}.scroll"), false);
        }
        let layers = matches!(self.part, Part::Layers(_));
        for (index, child) in self.children().iter().enumerate() {
            child.check_node(&format!("{place}.{name}[{index}]"), layers)?;
        }
        Ok(())
    }

    /// Whether the node's `live` keeps its own rules: `shown` alone, [`Code::BadLayout`] otherwise, an expression that
    /// keeps its own ([`crate::Expression::check`]).
    fn check_live(&self, place: &str) -> Result<(), Failure> {
        if let Some((property, _)) = self
            .live
            .given()
            .into_iter()
            .find(|(property, _)| *property != "shown")
        {
            return Err(bad_layout_hinted(
                format!(
                    "the node at {place} gives the live property `{property}`, and a node has `shown` alone"
                ),
                "give the property on the item in the node, whose kind has it, or leave it out of the node's `live`",
            ));
        }
        if let Some(shown) = &self.live.shown {
            shown
                .check()
                .map_err(|failure| node_failure(place, failure))?;
        }
        Ok(())
    }

    /// Whether every node's `shown` names values the board's state declares, of the types its operators take, and
    /// gives true or false ([`live_failure`]): `declared` gives the type of a name's starting value, `None` for a name
    /// the state does not declare. The first that does not is the failure, which names the node's place.
    pub fn check_shown(&self, declared: impl Fn(&Id) -> Option<StateType>) -> Result<(), Failure> {
        let types = |name: &Id| declared(name).map(Some);
        let mut failed = None;
        self.walk("layout", &mut |place, node| {
            if failed.is_none()
                && let Some(shown) = &node.live.shown
                && let Some(failure) = live_failure("shown", shown, &types)
            {
                failed = Some(node_failure(place, failure));
            }
        });
        failed.map_or(Ok(()), Err)
    }

    /// The names of the board's state the layout's nodes' `shown` read, depth first, with the place of the node that
    /// reads each, a name once for each place that names it.
    pub fn shown_names(&self) -> Vec<(String, &Id)> {
        let mut found = Vec::new();
        self.walk("layout", &mut |place, node| {
            if let Some(shown) = &node.live.shown {
                found.extend(
                    shown
                        .names()
                        .into_iter()
                        .map(|name| (place.to_owned(), name)),
                );
            }
        });
        found
    }

    /// Whether the layout's nodes read any value of the board's state through their `shown`: so that a layout without
    /// one costs no places to find the names.
    pub fn has_shown(&self) -> bool {
        self.live.shown.is_some() || self.children().iter().any(Self::has_shown)
    }

    /// Whether the node's `at` and `size` are where they may be, on a child of layers, and within their bounds; or a
    /// `size` on a `pages` node that is no child of layers, the size of its page in the full view (canvas #52), within
    /// its own.
    fn check_place(&self, place: &str, in_layers: bool) -> Result<(), Failure> {
        let page = !in_layers && matches!(self.part, Part::Pages { .. });
        let given = [("at", self.at), ("size", self.size)];
        for (key, value) in given {
            let Some(value) = value else {
                continue;
            };
            if page && key == "size" {
                let (least, most) = (Self::LEAST_PAGE_POINTS, Self::MOST_PAGE_POINTS);
                if !value.iter().all(|number| (least..=most).contains(number)) {
                    return Err(bad_layout_hinted(
                        format!(
                            "the pages node at {place} gives `size` as {value:?}, and a page's size is two numbers \
                             from {least} to {most} points"
                        ),
                        "give `size` as [width, height] in points, such as [1280, 720]: the size the full view lays \
                         the page out at, scaled to fit the window",
                    ));
                }
                continue;
            }
            if !in_layers {
                return Err(bad_layout_hinted(
                    format!(
                        "the node at {place} gives `{key}`, and only a child of a `layers` node is placed by `at` \
                         and `size`, and only a `pages` node takes `size` as the size of its page"
                    ),
                    "put the node in a `layers` node to place it by coordinates, or leave out `at` and `size`",
                ));
            }
            let most = Self::MOST_POINTS;
            let fits = |number: f64| match key {
                "at" => (0.0..=most).contains(&number),
                _ => number > 0.0 && number <= most,
            };
            if !value.iter().all(|number| fits(*number)) {
                let what = if key == "at" {
                    "two numbers from 0"
                } else {
                    "two numbers above 0"
                };
                return Err(bad_layout_hinted(
                    format!(
                        "the node at {place} gives `{key}` as {value:?}, and `{key}` is {what}, each at most {most} \
                         points"
                    ),
                    "give `at` as [x, y] from the top left of the layers' place, and `size` as [width, height], in \
                     points",
                ));
            }
        }
        Ok(())
    }

    /// The layout as removing the item `id` from the board leaves it: without that item, and without a node that it
    /// leaves empty. `None` when nothing is left, which means the default layout, one column.
    pub fn without_item(self, id: &Id) -> Option<Self> {
        self.without(&|own| own == id)
    }

    /// The layout as removing the items `ids` from the board leaves it, in one pass however many they are: the same
    /// as removing them one by one ([`Node::without_item`]), in any order.
    pub fn without_items(self, ids: &HashSet<Id>) -> Option<Self> {
        self.without(&|own| ids.contains(own))
    }

    /// The layout without the items `gone` picks, and without a row, column, pages, layers or scrolling region they
    /// leave empty.
    fn without(self, gone: &impl Fn(&Id) -> bool) -> Option<Self> {
        let part = match self.part {
            Part::Item(own) if gone(&own) => return None,
            Part::Item(own) => Part::Item(own),
            Part::Row(children) => Part::Row(Self::children_without(children, gone)?),
            Part::Column(children) => Part::Column(Self::children_without(children, gone)?),
            Part::Layers(children) => Part::Layers(Self::children_without(children, gone)?),
            Part::Pages { pages, page } => Part::Pages {
                pages: Self::children_without(pages, gone)?,
                page,
            },
            Part::Scroll(child) => Part::Scroll(Box::new(child.without(gone)?)),
        };
        Some(Self { part, ..self })
    }

    fn children_without(children: Vec<Self>, gone: &impl Fn(&Id) -> bool) -> Option<Vec<Self>> {
        let kept: Vec<Self> = children
            .into_iter()
            .filter_map(|child| child.without(gone))
            .collect();
        (!kept.is_empty()).then_some(kept)
    }
}

/// The failure of a `pages` node at `place` that turns on the name `name`, of the type `declared` in the board's
/// state, or not declared when that is `None`; none when it is a number. [`Code::NoSuchState`] for a name the state
/// does not declare, and [`Code::BadDocument`] for one of another type, as for a control's value.
pub fn page_failure(place: &str, name: &Id, declared: Option<StateType>) -> Option<Failure> {
    match declared {
        None => Some(Failure::new(
            Code::NoSuchState,
            format!(
                "the pages node at {place} turns on `{name}`, which the board's state does not declare"
            ),
            format!(
                "declare `{name}` in the board's `state` with a starting value, a number, such as 0 for the first \
                 page, or turn on a number it declares"
            ),
        )),
        Some(StateType::Number) => None,
        Some(declared) => Some(Failure::new(
            Code::BadDocument,
            format!(
                "the pages node at {place} turns on `{name}`, which is {}, and a pages node turns on a number",
                declared.a_value()
            ),
            format!(
                "turn on a number, or declare `{name}` with a starting value that is a number: a name keeps the type \
                 of its starting value"
            ),
        )),
    }
}

/// The problems of a document's layout with its state: each `pages` node must turn on a number the document's
/// `state` declares ([`page_failure`]), each name told once, at `layout`. `declared` gives the type of a name's
/// starting value, `None` for a name the state does not declare, and `Some(None)` for one it declares with a starting
/// value that does not read, which is a problem of its own already. A layout past [`MAX_LAYOUT_NODES`] is not read for
/// its names, as it is a problem of its own. The canvas and the command line check a document with it after the
/// values its controls show ([`control_problems`](crate::control_problems)), so that both tell the same problems in
/// the same order.
pub fn page_problems(
    layout: &Node,
    declared: impl Fn(&Id) -> Option<Option<StateType>>,
) -> Vec<Problem> {
    if layout.nodes() > MAX_LAYOUT_NODES {
        return Vec::new();
    }
    layout
        .pages_names()
        .into_iter()
        .filter_map(|(place, name)| {
            let declared = match declared(name) {
                None => None,
                Some(None) => return None,
                Some(Some(declared)) => Some(declared),
            };
            Some(Problem::new(
                "layout",
                None,
                page_failure(&place, name, declared)?,
            ))
        })
        .collect()
}

fn bad_layout(message: String) -> Failure {
    bad_layout_hinted(
        message,
        format!(
            "give every row and column at least one node and every weight a positive number, name each item once, \
             and keep rows and columns within {MAX_LAYOUT_DEPTH} nodes deep; docs/protocol.md shows a layout"
        ),
    )
}

fn bad_layout_hinted(message: String, hint: impl Into<String>) -> Failure {
    Failure::new(Code::BadLayout, message, hint)
}

/// What a node that gives none or several of the keys that name a part is told.
const EXACTLY_ONE: &str =
    "a layout node has exactly one of `row`, `column`, `item`, `pages`, `scroll` and `layers`";

/// The wire shape of a [`Node`]: the keys it may use.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    row: Option<Vec<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    column: Option<Vec<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pages: Option<Vec<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll: Option<Box<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layers: Option<Vec<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live: Option<Live>,
}

impl From<Node> for NodeWire {
    fn from(node: Node) -> Self {
        let mut wire = Self {
            // A weight of 1 is what an absent one means, so it is left out.
            weight: (node.weight != 1.0).then_some(node.weight),
            row: None,
            column: None,
            item: None,
            pages: None,
            page: None,
            scroll: None,
            layers: None,
            id: node.id,
            at: node.at,
            size: node.size,
            live: (!node.live.is_empty()).then_some(node.live),
        };
        match node.part {
            Part::Row(children) => wire.row = Some(children),
            Part::Column(children) => wire.column = Some(children),
            Part::Item(id) => wire.item = Some(id),
            Part::Pages { pages, page } => {
                wire.pages = Some(pages);
                wire.page = Some(page);
            }
            Part::Scroll(child) => wire.scroll = Some(child),
            Part::Layers(children) => wire.layers = Some(children),
        }
        wire
    }
}

impl TryFrom<NodeWire> for Node {
    type Error = &'static str;

    fn try_from(wire: NodeWire) -> Result<Self, Self::Error> {
        let given = [
            wire.row.is_some(),
            wire.column.is_some(),
            wire.item.is_some(),
            wire.pages.is_some(),
            wire.scroll.is_some(),
            wire.layers.is_some(),
        ];
        if given.iter().filter(|given| **given).count() != 1 {
            return Err(EXACTLY_ONE);
        }
        let part = match (wire.pages, wire.page) {
            (Some(pages), Some(page)) => Part::Pages { pages, page },
            (Some(_), None) => {
                return Err(
                    "a `pages` node names in `page` the value of the board's state that says which page shows",
                );
            }
            (None, Some(_)) => return Err("only a `pages` node has `page`"),
            (None, None) => match (wire.row, wire.column, wire.item, wire.scroll, wire.layers) {
                (Some(children), ..) => Part::Row(children),
                (_, Some(children), ..) => Part::Column(children),
                (_, _, Some(id), ..) => Part::Item(id),
                (.., Some(child), _) => Part::Scroll(child),
                (.., Some(children)) => Part::Layers(children),
                (None, None, None, None, None) => return Err(EXACTLY_ONE),
            },
        };
        Ok(Self {
            weight: wire.weight.unwrap_or(1.0),
            id: wire.id,
            at: wire.at,
            size: wire.size,
            live: wire.live.unwrap_or_default(),
            part,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(name: &str) -> Node {
        Node::new(Part::Item(Id::new(name).unwrap()))
    }

    #[test]
    fn a_two_up_and_a_weighted_document_read_back_the_same() {
        let two_up = Node::new(Part::Row(vec![item("before"), item("after")]));
        let wire = json!({ "row": [{ "item": "before" }, { "item": "after" }] });
        assert_eq!(serde_json::to_value(&two_up).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Node>(wire).unwrap(), two_up);

        let document = Node::new(Part::Column(vec![
            item("intro"),
            Node::new(Part::Row(vec![
                Node {
                    weight: 2.0,
                    ..item("figure")
                },
                item("legend"),
            ])),
        ]));
        let wire = json!({
            "column": [
                { "item": "intro" },
                { "row": [{ "item": "figure", "weight": 2.0 }, { "item": "legend" }] }
            ]
        });
        assert_eq!(serde_json::to_value(&document).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Node>(wire).unwrap(), document);
        assert!(document.check().is_ok());
        let names: Vec<&str> = document.items().iter().map(|id| id.as_str()).collect();
        assert_eq!(names, ["intro", "figure", "legend"]);
    }

    #[test]
    fn a_nodes_live_shown_reads_back_keeps_its_rules_and_is_checked_against_the_state() {
        let wire = json!({"column": [
            {"item": "a", "live": {"shown": {"value": "on"}}},
            {"row": [{"item": "b"}], "live": {"shown": {"gt": [{"value": "count"}, 2]}}}
        ]});
        let layout: Node = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&layout).unwrap(), wire);
        assert_eq!(layout.check(), Ok(()));
        assert!(layout.has_shown() && !item("a").has_shown());
        let names: Vec<(String, &str)> = layout
            .shown_names()
            .into_iter()
            .map(|(place, name)| (place, name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("layout.column[0]".to_owned(), "on"),
                ("layout.column[1]".to_owned(), "count")
            ]
        );
        let declared = |name: &Id| match name.as_str() {
            "on" => Some(StateType::Bool),
            "count" => Some(StateType::Text),
            _ => None,
        };
        let failure = layout.check_shown(declared).unwrap_err();
        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure
                .message
                .starts_with("the node at layout.column[1]: live.shown: `gt` takes numbers"),
            "{}",
            failure.message
        );
        let fine = |name: &Id| {
            (name.as_str() == "on")
                .then_some(StateType::Bool)
                .or(Some(StateType::Number))
        };
        assert_eq!(layout.check_shown(fine), Ok(()));

        let label: Node =
            serde_json::from_value(json!({"row": [{"item": "a", "live": {"label": "x"}}]}))
                .unwrap();
        let failure = label.check().unwrap_err();
        assert_eq!(failure.code, Code::BadLayout);
        assert!(
            failure
                .message
                .contains("the node at layout.row[0] gives the live property `label`, and a node has `shown` alone"),
            "{}",
            failure.message
        );
        let broken: Node = serde_json::from_value(
            json!({"row": [{"item": "a"}], "live": {"shown": {"format": ["{}"]}}}),
        )
        .unwrap();
        let failure = broken.check().unwrap_err();
        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure
                .message
                .starts_with("the node at layout: live.shown: the template"),
            "{}",
            failure.message
        );
        assert!(
            serde_json::from_value::<Node>(json!({"item": "a", "live": {"colour": 1}})).is_err()
        );
    }

    #[test]
    fn a_node_with_none_or_two_of_row_column_and_item_or_an_unknown_key_does_not_read() {
        for wrong in [
            json!({}),
            json!({ "weight": 2 }),
            json!({ "row": [], "item": "a" }),
            json!({ "item": "a", "wieght": 2 }),
            json!({ "grid": [] }),
        ] {
            assert!(
                serde_json::from_value::<Node>(wrong.clone()).is_err(),
                "{wrong} was read"
            );
        }
    }

    #[test]
    fn an_empty_container_a_bad_weight_and_an_item_named_twice_are_refused() {
        let empty: Node =
            serde_json::from_value(json!({ "column": [{ "item": "a" }, { "row": [] }] })).unwrap();
        let negative: Node =
            serde_json::from_value(json!({ "row": [{ "item": "a", "weight": -1 }] })).unwrap();
        let zero: Node =
            serde_json::from_value(json!({ "row": [{ "item": "a", "weight": 0 }] })).unwrap();
        let twice: Node =
            serde_json::from_value(json!({ "row": [{ "item": "a" }, { "item": "a" }] })).unwrap();
        let not_a_number = Node {
            weight: f64::NAN,
            ..item("a")
        };
        let too_heavy: Node = serde_json::from_value(
            json!({ "row": [{ "item": "a", "weight": 1e308 }, { "item": "b", "weight": 1e308 }] }),
        )
        .unwrap();
        for wrong in [empty, negative, zero, twice, not_a_number, too_heavy] {
            let failure = wrong.check().unwrap_err();
            assert_eq!(failure.code, Code::BadLayout, "{wrong:?}");
        }
    }

    #[test]
    fn a_layout_deeper_than_its_cap_is_refused() {
        // Rows inside one another around one item: as deep as there are nodes.
        let nested =
            |depth: usize| (1..depth).fold(item("a"), |inner, _| Node::new(Part::Row(vec![inner])));

        assert_eq!(nested(1).depth(), 1);
        assert_eq!(nested(MAX_LAYOUT_DEPTH).depth(), MAX_LAYOUT_DEPTH);
        assert!(nested(MAX_LAYOUT_DEPTH).check().is_ok());
        let failure = nested(MAX_LAYOUT_DEPTH + 1).check().unwrap_err();
        assert_eq!(failure.code, Code::BadLayout);
        assert!(failure.message.contains("deep"), "{}", failure.message);
        // At the cap, the layout still reads inside a call, whose JSON reader stops at a depth of its own.
        let call = serde_json::json!({
            "protocol": 1,
            "session": "s1",
            "request": {"command": "layout_set", "board": "plan", "layout": nested(MAX_LAYOUT_DEPTH)}
        });
        assert!(crate::read_call(&call.to_string()).is_ok());
    }

    #[test]
    fn a_layout_past_its_cap_of_nodes_is_too_large() {
        // Columns of one row each: 2 nodes for every item, and the outer column.
        let layout = |items: usize| {
            Node::new(Part::Column(
                (0..items)
                    .map(|number| Node::new(Part::Row(vec![item(&format!("i{number}"))])))
                    .collect(),
            ))
        };
        let most = (MAX_LAYOUT_NODES - 1) / 2;

        assert_eq!(layout(most).nodes(), 2 * most + 1);
        assert!(layout(most).check().is_ok());
        let failure = layout(most + 1).check().unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure.message.contains(&MAX_LAYOUT_NODES.to_string()),
            "{}",
            failure.message
        );
    }

    #[test]
    fn removing_an_item_takes_it_and_the_rows_and_columns_it_empties_out_of_the_layout() {
        let layout: Node = serde_json::from_value(json!({
            "column": [{ "item": "intro" }, { "row": [{ "item": "before" }, { "item": "after" }], "weight": 3 }]
        }))
        .unwrap();
        let without = |layout: &Node, name: &str| {
            layout
                .clone()
                .without_item(&Id::new(name).unwrap())
                .map(|node| serde_json::to_value(node).unwrap())
        };

        assert_eq!(
            without(&layout, "after"),
            Some(
                json!({ "column": [{ "item": "intro" }, { "row": [{ "item": "before" }], "weight": 3.0 }] })
            )
        );
        assert_eq!(
            without(&layout, "intro"),
            Some(
                json!({ "column": [{ "row": [{ "item": "before" }, { "item": "after" }], "weight": 3.0 }] })
            )
        );
        assert_eq!(
            without(&layout, "elsewhere"),
            Some(serde_json::to_value(&layout).unwrap())
        );

        let two_up: Node = serde_json::from_value(
            json!({ "column": [{ "item": "intro" }, { "row": [{ "item": "before" }] }] }),
        )
        .unwrap();
        assert_eq!(
            without(&two_up, "before"),
            Some(json!({ "column": [{ "item": "intro" }] }))
        );
        assert_eq!(without(&item("intro"), "intro"), None);
        let lone_row = Node::new(Part::Row(vec![item("a")]));
        assert_eq!(without(&lone_row, "a"), None);
    }

    #[test]
    fn removing_items_at_once_leaves_the_layout_that_removing_them_one_by_one_leaves() {
        let layout: Node = serde_json::from_value(json!({
            "column": [
                { "item": "intro" },
                { "row": [{ "item": "before", "weight": 2 }, { "column": [{ "item": "after" }, { "item": "next" }] }] },
                { "row": [{ "item": "legend" }], "weight": 3 }
            ]
        }))
        .unwrap();
        for names in [
            &[][..],
            &["after"],
            &["after", "next"],
            &["next", "legend", "elsewhere"],
            &["before", "after", "next"],
            &["intro", "before", "after", "next", "legend"],
        ] {
            let ids: HashSet<Id> = names.iter().map(|name| Id::new(*name).unwrap()).collect();
            for order in [names.to_vec(), names.iter().rev().copied().collect()] {
                let one_by_one = order.iter().try_fold(layout.clone(), |layout, name| {
                    layout.without_item(&Id::new(*name).unwrap())
                });
                assert_eq!(
                    layout.clone().without_items(&ids),
                    one_by_one,
                    "{names:?} in the order {order:?}"
                );
            }
        }
        assert_eq!(
            layout
                .without_items(&["after", "next"].map(|name| Id::new(name).unwrap()).into())
                .map(|node| serde_json::to_value(node).unwrap()),
            Some(json!({
                "column": [{ "item": "intro" }, { "row": [{ "item": "before", "weight": 2.0 }] }, {
                    "row": [{ "item": "legend" }], "weight": 3.0
                }]
            }))
        );
    }

    fn read(wire: serde_json::Value) -> Node {
        serde_json::from_value(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"))
    }

    /// Reads `wire`, writes it back the same, and checks it.
    fn round_trip(wire: serde_json::Value) -> Node {
        let node = read(wire.clone());
        assert_eq!(serde_json::to_value(&node).unwrap(), wire);
        assert_eq!(node.check(), Ok(()), "{wire}");
        node
    }

    #[test]
    fn pages_a_scrolling_region_layers_and_a_node_id_read_back_the_same() {
        let deck = round_trip(json!({
            "pages": [{ "item": "one" }, { "column": [{ "item": "two" }, { "item": "notes" }] }, { "item": "three" }],
            "page": "slide",
            "id": "deck"
        }));
        assert_eq!(deck.id, Some(Id::new("deck").unwrap()));
        let Part::Pages { pages, page } = &deck.part else {
            panic!("{deck:?}");
        };
        assert_eq!((pages.len(), page.as_str()), (3, "slide"));

        let feed = round_trip(json!({
            "column": [{ "item": "head" }, { "scroll": { "column": [{ "item": "a" }, { "item": "b" }] }, "id": "feed" }, { "item": "foot" }]
        }));
        assert!(feed.has_scroll() && !deck.has_scroll());
        assert!(matches!(feed.children()[1].part, Part::Scroll(_)));

        let map = round_trip(json!({
            "layers": [{ "item": "map" }, { "item": "pin", "at": [120.0, 40.5], "size": [24.0, 24.0] }, { "item": "tag", "at": [0.0, 0.0] }]
        }));
        let pin = &map.children()[1];
        assert_eq!(
            (pin.at, pin.size),
            (Some([120.0, 40.5]), Some([24.0, 24.0]))
        );
        assert_eq!(map.children()[0].at, None);

        let names: Vec<&str> = [&deck, &feed, &map]
            .iter()
            .flat_map(|node| node.items())
            .map(Id::as_str)
            .collect();
        assert_eq!(
            names,
            [
                "one", "two", "notes", "three", "head", "a", "b", "foot", "map", "pin", "tag"
            ]
        );
        // The new nodes count among the layout's nodes, and a scrolling region is one node deeper.
        assert_eq!((deck.nodes(), deck.depth()), (6, 3));
        assert_eq!((feed.nodes(), feed.depth()), (7, 4));
        assert_eq!((map.nodes(), map.depth()), (4, 2));
    }

    #[test]
    fn a_node_of_two_parts_pages_without_its_page_or_a_page_without_pages_does_not_read() {
        for (wrong, says) in [
            (json!({ "pages": [{ "item": "a" }] }), "names in `page`"),
            (
                json!({ "item": "a", "page": "slide" }),
                "only a `pages` node",
            ),
            (
                json!({ "scroll": { "item": "a" }, "layers": [] }),
                "exactly one of",
            ),
            (
                json!({ "layers": [{ "item": "a" }], "item": "b" }),
                "exactly one of",
            ),
            (json!({ "scroll": [{ "item": "a" }] }), "invalid type"),
            (json!({ "item": "a", "at": [1, 2, 3] }), "invalid length"),
            (json!({ "item": "a", "id": "not an id" }), "id"),
        ] {
            let error = serde_json::from_value::<Node>(wrong.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{wrong}: {error}");
        }
    }

    /// The failure `wire` is refused with, which must be `bad_layout`.
    fn refused(wire: serde_json::Value) -> Failure {
        let failure = read(wire.clone()).check().unwrap_err();
        assert_eq!(failure.code, Code::BadLayout, "{wire}: {failure:?}");
        failure
    }

    #[test]
    fn a_pages_node_with_no_pages_is_refused_at_its_place() {
        let failure =
            refused(json!({ "column": [{ "item": "a" }, { "pages": [], "page": "slide" }] }));
        assert_eq!(
            failure.message,
            "the pages node at layout.column[1] has no pages"
        );
        let layers = refused(json!({ "scroll": { "layers": [] } }));
        assert_eq!(
            layers.message,
            "the layers node at layout.scroll has no nodes"
        );
    }

    #[test]
    fn at_or_size_on_a_node_that_is_no_child_of_layers_is_refused_at_its_place() {
        let at = refused(json!({ "row": [{ "item": "a", "at": [1, 2] }] }));
        let size =
            refused(json!({ "layers": [{ "column": [{ "item": "a", "size": [10, 10] }] }] }));
        let root = refused(json!({ "item": "a", "at": [0, 0] }));

        assert!(
            at.message.starts_with(
                "the node at layout.row[0] gives `at`, and only a child of a `layers` node"
            ),
            "{}",
            at.message
        );
        assert!(
            size.message
                .starts_with("the node at layout.layers[0].column[0] gives `size`"),
            "{}",
            size.message
        );
        assert!(
            root.message.starts_with("the node at layout gives `at`"),
            "{}",
            root.message
        );
    }

    #[test]
    fn a_size_that_is_not_positive_or_a_place_past_its_bounds_is_refused_at_its_place() {
        let zero =
            refused(json!({ "layers": [{ "item": "a" }, { "item": "b", "size": [0, 10] }] }));
        let negative =
            refused(json!({ "layers": [{ "item": "a", "at": [5, 5], "size": [10, -1] }] }));
        let left = refused(json!({ "layers": [{ "item": "a", "at": [-1, 0] }] }));
        let far = refused(json!({ "layers": [{ "item": "a", "at": [0, 100_001] }] }));

        assert!(
            zero.message.starts_with("the node at layout.layers[1] gives `size` as [0.0, 10.0], and `size` is two numbers above 0"),
            "{}",
            zero.message
        );
        assert!(
            negative
                .message
                .starts_with("the node at layout.layers[0] gives `size`"),
            "{}",
            negative.message
        );
        assert!(
            left.message.contains("`at` is two numbers from 0"),
            "{}",
            left.message
        );
        assert!(
            far.message.contains("at most 100000 points"),
            "{}",
            far.message
        );
        assert_eq!(
            read(
                json!({ "layers": [{ "item": "a", "at": [100_000, 0], "size": [100_000, 0.5] }] })
            )
            .check(),
            Ok(())
        );
    }

    #[test]
    fn a_pages_node_gives_the_size_of_its_page_within_its_bounds_and_the_first_such_node_is_found()
    {
        let deck = json!({ "pages": [{ "item": "a" }, { "item": "b" }], "page": "slide", "id": "deck",
                           "size": [1280.0, 720.0] });
        let layout = read(json!({ "column": [{ "item": "count" }, deck.clone()] }));
        assert_eq!(serde_json::to_value(&layout).unwrap()["column"][1], deck);
        assert_eq!(layout.check(), Ok(()));
        let sized = layout
            .sized_pages()
            .expect("the deck gives its page's size");
        assert_eq!(
            (sized.id.as_ref().map(Id::as_str), sized.size),
            (Some("deck"), Some([1280.0, 720.0]))
        );
        // Each side from 100 to 10,000 points, the ends among them.
        let ends = read(json!({ "pages": [{ "item": "a" }], "page": "p", "size": [100, 10_000] }));
        assert_eq!(ends.check(), Ok(()));
        assert_eq!(ends.sized_pages(), Some(&ends));
        for wrong in [
            json!([99, 720]),
            json!([1280, 10_001]),
            json!([0, 720]),
            json!([-1280, 720]),
        ] {
            let failure = refused(json!({ "column": [{ "item": "x" },
                { "pages": [{ "item": "a" }], "page": "p", "size": wrong }] }));
            assert!(
                failure
                    .message
                    .starts_with("the pages node at layout.column[1] gives `size` as")
                    && failure.message.contains("from 100 to 10000 points"),
                "{wrong}: {}",
                failure.message
            );
        }
        // On any other node it is refused as before; in layers it places the pages node, and gives no page's size.
        let item = refused(json!({ "column": [{ "item": "a", "size": [1280, 720] }] }));
        assert!(
            item.message
                .starts_with("the node at layout.column[0] gives `size`, and only a child"),
            "{}",
            item.message
        );
        let placed = read(json!({ "layers": [{ "item": "map" },
            { "pages": [{ "item": "a" }], "page": "p", "size": [50, 50] }] }));
        assert_eq!(placed.check(), Ok(()));
        assert_eq!(placed.sized_pages(), None);
        // The first in the layout's order, depth first; a pages node inside a placed one counts.
        let nested = read(json!({ "row": [
            { "column": [{ "pages": [{ "item": "a" }], "page": "p", "id": "first", "size": [400, 300] }] },
            { "pages": [{ "item": "b" }], "page": "q", "id": "second", "size": [800, 600] }
        ] }));
        assert_eq!(
            nested
                .sized_pages()
                .and_then(|node| node.id.as_ref())
                .map(Id::as_str),
            Some("first")
        );
        let inside = read(json!({ "layers": [{ "item": "map" }, { "column": [
            { "pages": [{ "item": "a" }], "page": "p", "id": "inner", "size": [400, 300] }
        ] }] }));
        assert_eq!(
            inside
                .sized_pages()
                .and_then(|node| node.id.as_ref())
                .map(Id::as_str),
            Some("inner")
        );
        assert_eq!(
            read(json!({ "pages": [{ "item": "a" }], "page": "p" })).sized_pages(),
            None
        );
    }

    #[test]
    fn a_node_id_given_twice_is_refused_with_both_places_and_node_ids_are_apart_from_item_ids() {
        let failure = refused(json!({
            "column": [{ "item": "a", "id": "x" }, { "scroll": { "item": "b", "id": "x" } }]
        }));
        assert_eq!(
            failure.message,
            "the layout gives the node id `x` to the nodes at layout.column[0] and at layout.column[1].scroll"
        );
        // A node may have the id of an item, its own or another's.
        assert_eq!(
            read(json!({ "row": [{ "item": "a", "id": "a" }, { "item": "b", "id": "c" }], "id": "b" })).check(),
            Ok(())
        );
    }

    #[test]
    fn the_caps_of_depth_and_nodes_count_pages_scrolling_regions_and_layers() {
        // A scrolling region around pages around layers, and so on, around one item: as deep as there are nodes.
        let nested = |depth: usize| {
            (1..depth).fold(item("a"), |inner, level| match level % 3 {
                0 => Node::new(Part::Scroll(Box::new(inner))),
                1 => Node::new(Part::Pages {
                    pages: vec![inner],
                    page: Id::new("slide").unwrap(),
                }),
                _ => Node::new(Part::Layers(vec![inner])),
            })
        };
        assert_eq!(nested(MAX_LAYOUT_DEPTH).depth(), MAX_LAYOUT_DEPTH);
        assert!(nested(MAX_LAYOUT_DEPTH).check().is_ok());
        let deep = nested(MAX_LAYOUT_DEPTH + 1).check().unwrap_err();
        assert_eq!(deep.code, Code::BadLayout);
        assert!(deep.message.contains("deep"), "{}", deep.message);
        // At the cap, it still reads inside a call.
        let call = json!({
            "protocol": 1,
            "session": "s1",
            "request": {"command": "layout_set", "board": "plan", "layout": nested(MAX_LAYOUT_DEPTH)}
        });
        assert!(crate::read_call(&call.to_string()).is_ok());

        // Layers of one scrolling region each: 2 nodes for every item, and the layers.
        let wide = |items: usize| {
            Node::new(Part::Layers(
                (0..items)
                    .map(|number| Node::new(Part::Scroll(Box::new(item(&format!("i{number}"))))))
                    .collect(),
            ))
        };
        let most = (MAX_LAYOUT_NODES - 1) / 2;
        assert_eq!(wide(most).nodes(), MAX_LAYOUT_NODES - 1);
        assert!(wide(most).check().is_ok());
        assert_eq!(wide(most + 1).check().unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_pages_node_turns_on_a_number_the_state_declares_and_each_name_is_told_once() {
        let layout = read(json!({
            "column": [
                { "pages": [{ "item": "a" }], "page": "slide" },
                { "row": [{ "pages": [{ "item": "b" }], "page": "tab" }, { "pages": [{ "item": "c" }], "page": "slide" }] },
                { "scroll": { "pages": [{ "item": "d" }], "page": "mood" } },
                { "pages": [{ "item": "e" }], "page": "broken" }
            ]
        }));
        let names: Vec<(String, &str)> = layout
            .pages_names()
            .into_iter()
            .map(|(place, name)| (place, name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("layout.column[0]".to_owned(), "slide"),
                ("layout.column[1].row[0]".to_owned(), "tab"),
                ("layout.column[2].scroll".to_owned(), "mood"),
                ("layout.column[3]".to_owned(), "broken"),
            ]
        );
        // The names alone, without the places, a name once for each node that names it.
        assert_eq!(
            layout
                .page_names()
                .into_iter()
                .map(Id::as_str)
                .collect::<Vec<_>>(),
            ["slide", "tab", "slide", "mood", "broken"]
        );
        // `slide` a number, `tab` not declared, `mood` text, and `broken` declared with a value that did not read.
        let declared = |name: &Id| match name.as_str() {
            "slide" => Some(Some(StateType::Number)),
            "mood" => Some(Some(StateType::Text)),
            "broken" => Some(None),
            _ => None,
        };

        let problems = page_problems(&layout, declared);

        let found: Vec<(&str, Code, &str)> = problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code, problem.message.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "layout",
                    Code::NoSuchState,
                    "the pages node at layout.column[1].row[0] turns on `tab`, which the board's state does not declare"
                ),
                (
                    "layout",
                    Code::BadDocument,
                    "the pages node at layout.column[2].scroll turns on `mood`, which is text, and a pages node turns \
                     on a number"
                ),
            ]
        );
        let first = layout
            .check_pages(|name| declared(name).flatten())
            .unwrap_err();
        assert_eq!(first.code, Code::NoSuchState);
        assert!(first.message.contains("`tab`"), "{}", first.message);
        assert_eq!(layout.check_pages(|_| Some(StateType::Number)), Ok(()));
    }

    #[test]
    fn removing_items_takes_the_pages_layers_and_scrolling_regions_they_empty_out_of_the_layout() {
        let layout = read(json!({
            "column": [
                { "pages": [{ "item": "one" }, { "item": "two" }], "page": "slide", "id": "deck" },
                { "scroll": { "item": "feed" }, "weight": 2 },
                { "layers": [{ "item": "map" }, { "item": "pin", "at": [4, 4], "size": [8, 8] }] }
            ]
        }));
        let without = |names: &[&str]| {
            let ids: HashSet<Id> = names.iter().map(|name| Id::new(*name).unwrap()).collect();
            layout
                .clone()
                .without_items(&ids)
                .map(|node| serde_json::to_value(node).unwrap())
        };

        assert_eq!(
            without(&["one", "feed", "map"]),
            Some(json!({
                "column": [
                    { "pages": [{ "item": "two" }], "page": "slide", "id": "deck" },
                    { "layers": [{ "item": "pin", "at": [4.0, 4.0], "size": [8.0, 8.0] }] }
                ]
            }))
        );
        assert_eq!(
            without(&["one", "two", "map", "pin"]),
            Some(json!({ "column": [{ "scroll": { "item": "feed" }, "weight": 2.0 }] }))
        );
        assert_eq!(without(&["one", "two", "feed", "map", "pin"]), None);
    }

    #[test]
    fn the_page_shown_is_the_first_below_0_the_last_past_the_end_and_the_one_below_a_fraction() {
        let shown = |value: f64| Part::shown_page(Some(value), 3);
        assert_eq!(
            [
                -2.0,
                -0.5,
                0.0,
                0.99,
                1.0,
                1.7,
                2.0,
                3.0,
                1e300,
                f64::INFINITY
            ]
            .map(shown),
            [0, 0, 0, 0, 1, 1, 2, 2, 2, 2]
        );
        assert_eq!(Part::shown_page(None, 3), 0);
        assert_eq!(Part::shown_page(Some(f64::NAN), 3), 0);
        assert_eq!(Part::shown_page(Some(5.0), 0), 0);
    }
}
