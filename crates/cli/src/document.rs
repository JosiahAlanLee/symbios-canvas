//! What `canvas board apply` reads: a board's document, from a file or stdin, with the files its items name read as
//! `canvas item put --file` reads them, each named in the call by its content's hash; what `canvas board patch`
//! reads: a list of changes to a board, whose puts' files are read so ([`read_patch`]); and what `canvas state set`
//! reads from a file or stdin: values of a board's state ([`read_values`]).
//!
//! A document is the JSON of a `board_apply` request without its command and board: `title`, `items`, `layout` and
//! `state`, each of which may be left out. An item is as `item_put` carries it, and its content may give `file`, a
//! path, in place of the kind's own field, and a scene's node `file` in place of its `model`, a GLB or a glTF, with the
//! files beside a glTF that it names, which are kept first too (canvas #22). The command line reads every item on its
//! own, so that a problem in one leaves the rest to be checked, and checks the document as the canvas does, with the
//! canvas's own checks ([`document_problems`], [`state_problems`]), so that it answers with every problem the document
//! shows, each with its place, before anything goes out. What only the canvas can check, an image's pixels and a
//! content named by its hash, the canvas checks, and answers so as well.
//!
//! And the other way (canvas #93): a board as `board_get` answers it ([`board_of`]), written as such a document
//! ([`of_board`]), for `canvas board get --document`, so that a later session edits it and applies it again. A
//! document that is what `board get` prints, or a command's whole answer, or that names a content as `board get`
//! describes one, is told so.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use symbios_canvas_protocol::track::{Found, Listed, Track, Transition};
use symbios_canvas_protocol::{
    Action, Board, Change, Clocks, Code, Content, ContentHash, Failure, HeldItem, Id, Item,
    ItemSet, Keys, Kind, Links, Live, MAX_LAYOUT_NODES, MAX_LINE_BYTES, MAX_PATCH_CHANGES,
    MAX_STATE_NAMES, Mark, Node, Problem, SharedCells, Sound, SoundSource, State, StateType,
    StateValue, When, action_problems, board_expression_problem, board_marks_problem,
    board_scenes_problem, check_label, check_layouts_len, check_span_links, check_state_change,
    clock_problems, clock_use_problems, content_cap_failure, control_problems, document_problems,
    doing_problems, live_problems, page_problems, sound_use_problems, state_problems,
    track_problems,
};

use crate::Env;
use crate::content;

/// A board's document, read and checked, its files named by their hashes: what a `board_apply` call carries, and
/// the files its contents come from.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// The title on the board's tab; the board's id when the document gives none.
    pub title: Option<String>,
    /// The board's items, in their order.
    pub items: Vec<Item>,
    /// The board's layout; the default, one column, when the document gives none.
    pub layout: Option<Node>,
    /// The names of the board's state, each with its starting value; none when the document declares none.
    pub state: State,
    /// The keys the board binds, each with the actions it runs; none when the document binds none.
    pub keys: Keys,
    /// What the board does as its values change; nothing when the document gives no `when`.
    pub when: Vec<When>,
    /// The clocks the board runs, by name; none when the document declares none.
    pub clocks: Clocks,
    /// The tracks that move the board's properties with its clocks (canvas #50); none when the document gives none.
    pub tracks: Vec<Track>,
    /// The transitions that ease the board's properties to their new values (canvas #50); none when the document gives
    /// none.
    pub transitions: Vec<Transition>,
    /// The files the items name, each once, in the order the document first names them.
    pub files: Vec<Named>,
}

/// A file an item names, and the content read from it; or a content a kit command wrote, which the command holds
/// ([`Named::held`], [`by_hash`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// The hash of the content as the store keeps it, which the item names.
    pub hash: ContentHash,
    /// The kind the file is read as, or [`content::BESIDE`] for a file beside a glTF, read as its own bytes.
    pub kind: String,
    /// The path, as the document gives it, or a glTF's folder joined with the path it gives for a file beside it;
    /// empty for a content the command holds.
    pub path: String,
    /// Where the document first names it, for a problem with it later.
    pub at: String,
    /// The item that first names it.
    pub item: Id,
    /// The content's bytes as the store keeps them, for a content no file holds, which the command wrote; `None` for
    /// a file's, which is read again for its put.
    pub held: Option<Vec<u8>>,
}

impl Named {
    /// The content's bytes as the store keeps them, for a put: those it holds, or those of its file, read again; or,
    /// for a file that changed since it was read first, the problem at its place, as the item names what it held then.
    /// A pipe gives its bytes once, so that one read again gives none or others: its problem says so.
    pub fn stored(&self, env: &Env) -> Result<Vec<u8>, Problem> {
        if let Some(held) = &self.held {
            return Ok(held.clone());
        }
        // A file beside a glTF is its own bytes, which the model's check read as they are (canvas #22), up to the cap of
        // a content put in parts (canvas #60).
        let read = if self.kind == content::BESIDE {
            content::read_within(Some(&self.path), content::most_bytes(content::BESIDE), env)
        } else {
            content::load_stored(&self.kind, Some(&self.path), None, env)
        };
        let problem = |failure: Failure| Problem::new(&self.at, Some(&self.item), failure);
        let given_once = || {
            std::fs::metadata(&self.path)
                .is_ok_and(|meta| !meta.is_file())
                .then(|| {
                    problem(Failure::new(
                        Code::Io,
                        format!(
                            "{} is not a file on disk, and gave its content once: the command reads a file \
                             twice, once to name its content and once to send it",
                            self.path
                        ),
                        "write it to a file first, and name that file",
                    ))
                })
        };
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(failure) => return Err(given_once().unwrap_or_else(|| problem(failure))),
        };
        if ContentHash::of(&bytes) != self.hash {
            return Err(given_once().unwrap_or_else(|| {
                problem(Failure::new(
                    Code::Io,
                    format!("{} changed while the command read it", self.path),
                    "apply the document again once the file is written",
                ))
            }));
        }
        Ok(bytes)
    }
}

/// A document as it is written: its items, its layout, its state, its keys and its whens, kept as their text, each
/// read on its own after.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written<'a> {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, borrow)]
    items: Vec<&'a RawValue>,
    #[serde(default, borrow)]
    layout: Option<&'a RawValue>,
    #[serde(default, borrow)]
    state: Option<&'a RawValue>,
    #[serde(default, borrow)]
    keys: Option<&'a RawValue>,
    #[serde(default, borrow, rename = "when")]
    whens: Option<&'a RawValue>,
    #[serde(default, borrow)]
    clocks: Option<&'a RawValue>,
    #[serde(default, borrow)]
    tracks: Option<&'a RawValue>,
    #[serde(default, borrow)]
    transitions: Option<&'a RawValue>,
}

/// A document's `state` as it is written: each name as written with its starting value's text, in the order written,
/// a name given twice twice, so that each name and each value is read on its own.
struct WrittenState<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for WrittenState<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for Entries<'a> {
            type Value = WrittenState<'a>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of names, each with its starting value")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, &'a RawValue>()? {
                    entries.push((name, value));
                }
                Ok(WrittenState(entries))
            }
        }

        deserializer.deserialize_map(Entries(std::marker::PhantomData))
    }
}

/// What is read of an item first: its id, for its problems, and whether its content names a file. Anything else is
/// passed over, and read with the item.
#[derive(Deserialize)]
struct Glance {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    content: Option<ContentGlance>,
}

/// What is read of a content first: whether it gives `file`; its kind, which tells a sound item among those that do
/// not read (canvas #30); and the names of the fields it gives, each passed over unread but those two, which tell a
/// content as `board get` describes it (canvas #93).
struct ContentGlance {
    file: Option<serde_json::Value>,
    kind: Option<serde_json::Value>,
    names: Vec<String>,
}

impl<'de> Deserialize<'de> for ContentGlance {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;

        impl<'de> Visitor<'de> for Fields {
            type Value = ContentGlance;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a content: an object of its kind and its fields")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut glance = ContentGlance {
                    file: None,
                    kind: None,
                    names: Vec::new(),
                };
                while let Some(name) = map.next_key::<String>()? {
                    match name.as_str() {
                        "file" => glance.file = map.next_value()?,
                        "kind" => glance.kind = map.next_value()?,
                        // A content's own matter, which may be long, is passed over, not kept.
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                    glance.names.push(name);
                }
                Ok(glance)
            }
        }

        deserializer.deserialize_map(Fields)
    }
}

/// The fields `board get` describes a content with that no content is put with (canvas #93): an image's format and
/// pixels, a sound's length, rate and channels, the size a drawing is drawn at, a 3D view's models and bounds, a
/// feed's count of entries, and the links a styled text's spans name.
const HELD_ALWAYS: [&str; 11] = [
    "secs", "models", "entries", "format", "width", "height", "rate", "channels", "drawn",
    "bounds", "links",
];

/// The fields `board get` describes a content the store holds with beside its hash, which a content named by its
/// hash is never put with (canvas #93): its size in bytes, and its counts and facts, whose names are those of its
/// kind's own fields.
const HELD_BESIDE_HASH: [&str; 8] = [
    "size", "columns", "rows", "spans", "lines", "diff", "shapes", "view",
];

impl ContentGlance {
    /// The field that tells it is a content as `board get` describes it rather than as it is put, if one does: one
    /// that no content is put with, or one beside its `hash` that a content named by its hash is not put with.
    fn described(&self) -> Option<&'static str> {
        let given = |field: &str| self.names.iter().any(|name| name == field);
        let beside_hash: &[&'static str] = if given("hash") {
            &HELD_BESIDE_HASH
        } else {
            &[]
        };
        HELD_ALWAYS
            .iter()
            .chain(beside_hash)
            .copied()
            .find(|field| given(field))
    }
}

/// What an item whose content gives `field`, which only `canvas board get` describes a content with, is told to do
/// (canvas #93).
fn described_hint(field: &str) -> String {
    format!(
        "`{field}` here is what `canvas board get` adds to describe a content: name a content the canvas holds by its \
         kind and hash alone, such as {{\"kind\": \"image\", \"hash\": \"...\", \"alt\": \"...\"}}, and give a sound, \
         a 3D view or a feed as it was put, without what the canvas read of it; `canvas board get <board> --document` \
         prints a whole board so"
    )
}

/// What a document that does not read is told when it is a command's answer rather than a document (canvas #93):
/// what `canvas board get` prints, whole or its result, which describes the board's contents rather than carrying
/// them; or another command's whole answer, such as what `canvas board get --document` prints, whose `result` is the
/// document. None for anything else. What tells them is read alone, each value passed over unread.
fn answer_hint(text: &str) -> Option<&'static str> {
    #[derive(Deserialize)]
    struct Told<'a> {
        #[serde(default)]
        board: Option<IgnoredAny>,
        #[serde(default)]
        items: Option<IgnoredAny>,
        #[serde(default)]
        ok: Option<IgnoredAny>,
        #[serde(default, borrow)]
        result: Option<&'a RawValue>,
    }
    let got = |told: &Told<'_>| told.board.is_some() && told.items.is_some();
    let told: Told<'_> = serde_json::from_str(text).ok()?;
    if got(&told) {
        return Some(GOT_HINT);
    }
    let result = told.result.filter(|_| told.ok.is_some())?;
    Some(
        if serde_json::from_str::<Told<'_>>(result.get()).is_ok_and(|result| got(&result)) {
            GOT_HINT
        } else {
            ANSWER_HINT
        },
    )
}

/// An item whose content names a file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileItem {
    id: Id,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    mark: bool,
    #[serde(default)]
    marks: Vec<Mark>,
    content: FileContent,
    #[serde(default, rename = "do")]
    actions: Vec<Action>,
    #[serde(default)]
    links: Links,
    #[serde(default)]
    live: Live,
}

/// A content that names a file: its kind, the path, for an image its words, and for a sound its own fields (canvas
/// #30).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileContent {
    kind: String,
    file: String,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default, rename = "loop")]
    looped: Option<bool>,
    #[serde(default)]
    volume: Option<f64>,
}

/// What every problem of a document that does not read is told to do.
const UNREAD_HINT: &str = "write the document as JSON: {\"title\": ..., \"items\": [...], \"layout\": ..., \"state\": \
                           {...}, \"keys\": {...}, \"when\": [...], \"clocks\": {...}, \"tracks\": [...], \"transitions\": [...]}, each item as `item_put` carries it, whose content may give \"file\" in place of its \
                           own field; `canvas help board apply` shows one, and `canvas kinds <kind>` gives a kind's fields";

/// What a document that is what `canvas board get` prints is told to do (canvas #93).
const GOT_HINT: &str = "this is what `canvas board get` prints, which describes a board's contents rather than \
                        carrying them: `canvas board get <board> --document` prints the board as a document to edit \
                        and apply again";

/// What a document that is another command's whole answer is told to do, such as what `canvas board get --document`
/// prints (canvas #93).
const ANSWER_HINT: &str = "this is a command's whole answer, {\"ok\": true, \"result\": ...}, rather than a document: \
                           apply its `result` alone, or have `canvas board get <board> --document --out <file>` write \
                           the document alone to a file";

/// What a document's `keys` or `when` that does not read is told to do.
const KEYS_HINT: &str = "write `keys` as an object of key names, each with a list of actions, such as {\"ArrowRight\": \
                         [{\"step\": \"page\"}]}, and `when` as a list of {\"changes\": \"<name>\", \"do\": [...]}; \
                         `canvas help board apply` shows one, and `canvas describe` lists the actions and the key names";

/// What a document's `state` that is not an object of names is told to do.
const STATE_HINT: &str = "write the state as an object of names, each with its starting value: a number, true or \
                          false, or a string, such as {\"bpm\": 90, \"key\": \"Am\"}";

/// What every problem of a patch that does not read is told to do.
const PATCH_HINT: &str = "write the patch as a JSON list of changes, each an object of one key: {\"put\": <item>}, \
                          {\"remove\": \"<item>\"}, {\"set\": {\"item\": \"<item>\", \"caption\": ...}}, \
                          {\"layout\": <node>}, {\"title\": ...} or {\"state\": {\"<name>\": <value>, ...}}; \
                          `canvas help board patch` says more";

/// What a layout that does not read is told to do.
const LAYOUT_HINT: &str = "write each node as an object with one of `row`, `column` or `item`, and a `weight` if it \
                           needs one; `canvas help layout set` says more";

/// A patch, read and checked, its files named by their hashes: what a `board_patch` call carries, and the files its
/// puts' contents come from.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    /// The changes, in their order.
    pub changes: Vec<Change>,
    /// The files the puts name, each once, in the order the patch first names them.
    pub files: Vec<Named>,
}

/// A patch written as the request without its command and board.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenPatch<'a> {
    #[serde(borrow)]
    changes: Vec<&'a RawValue>,
}

/// What is read of a change first: the keys it gives, each kept as its text, `null` too.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeGlance<'a> {
    #[serde(default, borrow, deserialize_with = "given")]
    put: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "given")]
    remove: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "given")]
    set: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "given")]
    layout: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "given")]
    title: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "given")]
    state: Option<&'a RawValue>,
}

/// A key's text, kept when it is `null` as well, which would read as no key at all.
fn given<'de: 'a, 'a, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<&'a RawValue>, D::Error> {
    <&RawValue>::deserialize(deserializer).map(Some)
}

/// What is read of a `set` first: the item it names, for its problems.
#[derive(Deserialize)]
struct SetGlance {
    #[serde(default)]
    item: Option<String>,
}

/// The document in the file at `path`, or on stdin when there is none, read and checked, with each file an item
/// names read as its kind and named by its content's hash; or every problem found, each with its place
/// ([`Failure::document`]). A document past the most a call carries is refused before it is read. A relative path in
/// it starts in the directory the command runs in, as for every command.
pub fn read(path: Option<&str>, env: &Env) -> Result<Document, Failure> {
    read_text(&text_of(path, env, Failure::document)?, env)
}

/// Each styled text, code view and drawing `document` carries in its items, named by its hash in its item's place,
/// and held among its files ([`Named::held`]), so that it is sent only when the canvas's store lacks it, as a file
/// is: what a kit command wrote, such as the code view of `canvas code`, travels once, and the same command again
/// sends none. The document was read and checked, so each one keeps its rules; one the store cannot hold fails, as
/// it would at its put.
pub fn by_hash(document: &mut Document) -> Result<(), Failure> {
    for (index, item) in document.items.iter_mut().enumerate() {
        let kind = match &item.content {
            Content::Styled { .. } => Kind::Styled,
            Content::Code(_) => Kind::Code,
            Content::Draw(_) => Kind::Draw,
            _ => continue,
        };
        let bytes = item.content.stored()?.into_owned();
        let hash = ContentHash::of(&bytes);
        item.content = Content::Stored {
            kind,
            hash: hash.clone(),
            alt: None,
        };
        if document.files.iter().all(|file| file.hash != hash) {
            document.files.push(Named {
                hash,
                kind: kind.name().to_owned(),
                path: String::new(),
                at: format!("items[{index}]"),
                item: item.id.clone(),
                held: Some(bytes),
            });
        }
    }
    Ok(())
}

/// The document `text`, read and checked as [`read`] reads the text of a file: one a kit command wrote
/// ([`crate::kit`]), for one.
pub fn read_text(text: &str, env: &Env) -> Result<Document, Failure> {
    let written: Written<'_> = serde_json::from_str(text).map_err(|error| {
        let hint = answer_hint(text).unwrap_or(UNREAD_HINT);
        Failure::document(vec![unread("document", hint, &error)])
    })?;

    // A layout that does not read, or is longer as it travels than a layout may be, is the document's last problem.
    let (layout, layout_problem) = match written.layout {
        None => (None, None),
        Some(raw) => match serde_json::from_str::<Option<Node>>(raw.get()) {
            Err(error) => (
                None,
                Some(Problem::new("layout", None, unread_layout(&error))),
            ),
            Ok(layout) => match travelling_len(layout.as_ref()).and_then(Node::check_text_len) {
                Ok(()) => (layout, None),
                // Spaces do not travel: only far more nodes than a layout may have make one this long.
                Err(failure) => (
                    None,
                    Some(Problem::new(
                        "layout",
                        None,
                        Failure {
                            hint: format!(
                                "lay out fewer items: a layout has at most {MAX_LAYOUT_NODES} nodes, and the items it \
                                 does not name follow below it, in the order they were put"
                            ),
                            ..failure
                        },
                    )),
                ),
            },
        },
    };
    // Each item glanced at first, for its id, which the document's checks need before the item is read.
    let glanced: Vec<(&RawValue, Option<Glance>)> = written
        .items
        .iter()
        .map(|raw| (*raw, serde_json::from_str(raw.get()).ok()))
        .collect();
    let mut items = Vec::with_capacity(glanced.len());
    // Where each item that read is among the document's items, for the checks of its controls.
    let mut read_at = Vec::with_capacity(glanced.len());
    let mut files: Vec<Named> = Vec::new();
    let mut named = HashSet::new();
    // The tables the items carry share one budget, as the canvas reads them in the call, and so do their spans and
    // their drawings; a content read from a file travels by its hash, and is not counted.
    let tables = SharedCells::begin();
    let mut problems = document_problems(
        written.title.as_deref(),
        &glanced,
        |(_, glance)| glanced_id(glance.as_ref()),
        layout.as_ref(),
        |index, (raw, glance)| {
            let ItemRead { item, files: read } = match item(raw.get(), glance.as_ref(), env) {
                Ok(read) => read,
                Err(failure) => return Some(failure),
            };
            for (hash, kind, path) in read {
                if named.insert(hash.clone()) {
                    files.push(Named {
                        hash,
                        kind,
                        path,
                        at: format!("items[{index}]"),
                        item: item.id.clone(),
                        held: None,
                    });
                }
            }
            items.push(item);
            read_at.push(index);
            None
        },
    );
    drop(tables);
    problems.extend(layout_problem);
    let StateWritten {
        state,
        problems: state_problems,
        declared,
    } = read_state(written.state);
    problems.extend(state_problems);
    // The keys and the whens, each read on its own: one that does not read is one problem, at its place.
    let keys: Option<Keys> = match written.keys {
        None => Some(Keys::default()),
        Some(raw) => serde_json::from_str(raw.get())
            .map_err(|error| problems.push(unread_doing("keys", &error)))
            .ok(),
    };
    let when: Option<Vec<When>> = match written.whens {
        None => Some(Vec::new()),
        Some(raw) => serde_json::from_str(raw.get())
            .map_err(|error| problems.push(unread_doing("when", &error)))
            .ok(),
    };
    let doing = (keys.unwrap_or_default(), when.unwrap_or_default());
    // The clocks, read on their own as well.
    let clocks: Clocks = match written.clocks {
        None => Clocks::default(),
        Some(raw) => serde_json::from_str(raw.get())
            .map_err(|error| problems.push(unread_clocks(&error)))
            .unwrap_or_default(),
    };
    // The tracks and the transitions, each read on its own, so that one that does not read is one problem, at its
    // place, and the rest are checked.
    let tracks: Owned<Track> = read_each(written.tracks, "tracks", TRACK_HINT, &mut problems);
    let transitions: Owned<Transition> = read_each(
        written.transitions,
        "transitions",
        TRANSITION_HINT,
        &mut problems,
    );
    // The values the controls show, the values the pages turn on, the keys and whens with their own rules, the
    // values the actions name, and the expressions of the live properties, as the canvas checks them: a state that
    // does not read says nothing of the values, and the keys and whens follow its problems.
    if let Some(declared) = declared {
        let declared = |name: &Id| declared.get(name.as_str()).copied();
        problems.extend(control_problems(
            read_at.iter().copied().zip(&items),
            declared,
        ));
        if let Some(layout) = &layout {
            problems.extend(page_problems(layout, declared));
        }
        problems.extend(doing_problems(&doing.0, &doing.1));
        problems.extend(action_problems(
            read_at
                .iter()
                .zip(&items)
                .map(|(index, item)| (*index, &item.id, item.actions.as_slice(), item.lists())),
            &doing.0,
            &doing.1,
            declared,
        ));
        problems.extend(clock_problems(&clocks, declared));
        problems.extend(live_problems(
            read_at
                .iter()
                .zip(&items)
                .map(|(index, item)| (*index, &item.id, &item.live)),
            layout.as_ref(),
            declared,
        ));
    } else {
        problems.extend(doing_problems(&doing.0, &doing.1));
    }
    problems.extend(clock_use_problems(
        read_at.iter().zip(&items).map(|(index, item)| {
            let control = match &item.content {
                Content::Control(control) => Some(control),
                _ => None,
            };
            (
                *index,
                &item.id,
                item.actions.as_slice(),
                item.lists(),
                &item.live,
                control,
            )
        }),
        layout.as_ref(),
        &doing.0,
        &doing.1,
        &clocks,
    ));
    // The sound items the document puts, whether or not each reads, as the canvas counts them, so that one with a
    // problem of its own is not told again as the problem of what names it (canvas #30).
    let sounds: HashSet<Id> = glanced
        .iter()
        .filter_map(|(_, glance)| {
            let glance = glance.as_ref()?;
            let kind = glance.content.as_ref()?.kind.as_ref()?;
            (kind == "sound").then(|| glanced_id(Some(glance)))?
        })
        .collect();
    problems.extend(sound_use_problems(
        read_at.iter().zip(&items).map(|(index, item)| {
            (
                *index,
                &item.id,
                item.actions.as_slice(),
                item.lists(),
                &item.live,
            )
        }),
        |id| sounds.contains(id),
        layout.as_ref(),
        &doing.0,
        &doing.1,
        &clocks,
    ));
    // The tracks and the transitions against the items, the layout and the clocks, as the canvas checks them; a
    // drawing named by its hash or read from a file is the canvas's to check for the shapes they name.
    let shapes: BTreeMap<&Id, HashMap<Id, bool>> = items
        .iter()
        .filter_map(|item| match &item.content {
            Content::Draw(drawing) => Some((&item.id, drawing.shape_ids())),
            _ => None,
        })
        .collect();
    let glanced_ids: HashSet<Id> = glanced
        .iter()
        .filter_map(|(_, glance)| glanced_id(glance.as_ref()))
        .collect();
    problems.extend(track_problems(
        Listed {
            given: tracks.given,
            read: tracks
                .read
                .iter()
                .map(|(index, track)| (*index, track))
                .collect(),
        },
        Listed {
            given: transitions.given,
            read: transitions
                .read
                .iter()
                .map(|(index, transition)| (*index, transition))
                .collect(),
        },
        &clocks,
        |id| match items.iter().find(|item| item.id == *id) {
            Some(item) => Found::Item {
                kind: item.content.kind(),
                live: &item.live,
                shapes: shapes.get(id),
                scene: item.scene_of(),
            },
            None if glanced_ids.contains(id) => Found::Unread,
            None => Found::Missing,
        },
        layout.as_ref(),
    ));
    // The board's scenes together, its marks together, then its expressions together, last, as the canvas checks
    // them, whatever the state declares.
    problems.extend(board_scenes_problem(read_at.iter().zip(&items).map(
        |(index, item)| (*index, &item.id, matches!(item.content, Content::Scene(_))),
    )));
    problems.extend(board_marks_problem(
        read_at
            .iter()
            .zip(&items)
            .map(|(index, item)| (*index, &item.id, item.marks.as_slice())),
    ));
    problems.extend(board_expression_problem(
        read_at.iter().zip(&items).map(|(index, item)| {
            (
                *index,
                &item.id,
                item.actions.as_slice(),
                item.lists(),
                &item.live,
            )
        }),
        layout.as_ref(),
        &doing.0,
        &doing.1,
        &clocks,
    ));
    if !problems.is_empty() {
        return Err(Failure::document(problems));
    }
    let (keys, when) = doing;
    Ok(Document {
        title: written.title,
        items,
        layout,
        state,
        keys,
        when,
        clocks,
        tracks: tracks.read.into_iter().map(|(_, track)| track).collect(),
        transitions: transitions
            .read
            .into_iter()
            .map(|(_, transition)| transition)
            .collect(),
        files,
    })
}

/// A document's `state` as [`read_state`] reads it.
struct StateWritten {
    /// The names whose starting values read, each with its starting value.
    state: State,
    /// Every problem found.
    problems: Vec<Problem>,
    /// The type of each name's starting value, by the name as written, or `None` for a starting value that does not
    /// read; nothing at all for a state that is not an object of names, which says nothing of the names it declares.
    declared: Option<BTreeMap<String, Option<StateType>>>,
}

/// A document's `state`, as it is written, read name by name and checked as the canvas checks it
/// ([`state_problems`]), each name and each starting value on its own, so that one with a problem leaves the rest to
/// be checked; with every problem found, each at its place, after those the canvas's checks find a name given twice.
/// A state that is not an object of names is one problem, at `state`.
fn read_state(written: Option<&RawValue>) -> StateWritten {
    let Some(written) = written else {
        return StateWritten {
            state: State::new(),
            problems: Vec::new(),
            declared: Some(BTreeMap::new()),
        };
    };
    let entries = match serde_json::from_str::<WrittenState<'_>>(written.get()) {
        Ok(WrittenState(entries)) => entries,
        Err(error) => {
            let failure = Failure::new(
                Code::BadDocument,
                format!("the state does not read: {}", without_place(&error)),
                STATE_HINT,
            );
            return StateWritten {
                state: State::new(),
                problems: vec![Problem::new("state", None, failure)],
                declared: None,
            };
        }
    };
    let mut read: BTreeMap<String, Result<StateValue, Failure>> = BTreeMap::new();
    let mut twice = Vec::new();
    for (name, raw) in entries {
        let value = StateValue::read(&name, raw);
        if read.contains_key(&name) {
            if !twice.contains(&name) {
                twice.push(name);
            }
            continue;
        }
        read.insert(name, value);
    }
    let mut problems = state_problems(
        read.iter()
            .map(|(name, value)| (name.as_str(), value.as_ref())),
    );
    twice.sort();
    for name in twice {
        let at = if Id::new(name.as_str()).is_ok() {
            format!("state.{name}")
        } else {
            "state".to_owned()
        };
        problems.push(Problem::new(
            at,
            None,
            Failure::new(
                Code::BadDocument,
                format!("`{name}` is declared twice in `state`"),
                "declare each name once, with its starting value",
            ),
        ));
    }
    let declared = read
        .iter()
        .map(|(name, value)| (name.clone(), value.as_ref().ok().map(StateValue::type_of)))
        .collect();
    let state = read
        .into_iter()
        .filter_map(|(name, value)| Some((Id::new(name).ok()?, value.ok()?)))
        .collect();
    StateWritten {
        state,
        problems,
        declared: Some(declared),
    }
}

/// The values a `state set` sends, from the file at `path`, or from stdin when there is none: the JSON object
/// `{"<name>": <value>, ...}`, each name an id given once, at most [`MAX_STATE_NAMES`] of them, and each value a
/// number, true or false, or a string within its caps, sent as typed; or every problem found, each at its value's
/// place, `values.bpm` ([`Failure::values`]). Whether the board declares each name, and of which type, the canvas
/// checks. Values past the most a call carries are refused before they are read.
pub fn read_values(path: Option<&str>, env: &Env) -> Result<State, Failure> {
    let text = text_of(path, env, Failure::values)?;
    let entries = match serde_json::from_str::<WrittenState<'_>>(&text) {
        Ok(WrittenState(entries)) => entries,
        Err(error) => {
            return Err(Failure::values(vec![Problem::new(
                format!("line {}, column {}", error.line(), error.column()),
                None,
                Failure::new(
                    Code::BadDocument,
                    format!("the values do not read: {}", without_place(&error)),
                    "write the values as a JSON object of names, each with its value: a number, true or false, or \
                     a string, such as {\"bpm\": 120, \"key\": \"Am\"}",
                ),
            )]));
        }
    };
    if entries.len() > MAX_STATE_NAMES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the values name {} names, past the {MAX_STATE_NAMES} a board's state holds",
                entries.len()
            ),
            "set fewer values at once",
        ));
    }
    let mut values = State::new();
    let mut problems = Vec::new();
    for (name, raw) in entries {
        let id = match Id::new(name.as_str()) {
            Ok(id) => id,
            Err(error) => {
                let mut failure = Failure::from(error);
                failure.message = format!("the name `{name}` is not an id: {}", failure.message);
                problems.push(Problem::new("values", None, failure));
                continue;
            }
        };
        let at = format!("values.{name}");
        if values.contains_key(&id) {
            problems.push(Problem::new(
                at,
                None,
                Failure::new(
                    Code::BadDocument,
                    format!("`{name}` is given twice"),
                    "give each name once, with its value",
                ),
            ));
            continue;
        }
        match StateValue::read(&name, raw).and_then(|value| value.check(&name).map(|()| value)) {
            Ok(value) => {
                values.insert(id, value);
            }
            Err(failure) => problems.push(Problem::new(at, None, failure)),
        }
    }
    if !problems.is_empty() {
        return Err(Failure::values(problems));
    }
    Ok(values)
}

/// The text of the document in the file at `path`, or on stdin when there is none: no longer than a call carries,
/// past a byte order mark, and UTF-8, or a problem at the place of the first byte that is not, which `problems`
/// says as a document's or a patch's.
fn text_of(
    path: Option<&str>,
    env: &Env,
    problems: fn(Vec<Problem>) -> Failure,
) -> Result<String, Failure> {
    let (mut bytes, from) = content::read_up_to(path, MAX_LINE_BYTES, env)?;
    if bytes.len() > MAX_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("{from} holds more than the {MAX_LINE_BYTES} bytes a document may hold"),
            "name large contents with \"file\", which travel once and on their own, or send less at once",
        ));
    }
    if bytes.starts_with("\u{feff}".as_bytes()) {
        bytes.drain(.."\u{feff}".len());
    }
    String::from_utf8(bytes).map_err(|error| {
        // Where the first byte that is not UTF-8 stands, as the place of a document that does not read is said.
        let read = &error.as_bytes()[..error.utf8_error().valid_up_to()];
        let line = read.iter().filter(|byte| **byte == b'\n').count() + 1;
        let column = read.len()
            - read
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |end| end + 1)
            + 1;
        problems(vec![Problem::new(
            format!("line {line}, column {column}"),
            None,
            Failure::new(
                Code::BadDocument,
                format!("{from} is not UTF-8 there: {}", error.utf8_error()),
                "write the document as JSON in UTF-8",
            ),
        )])
    })
}

/// The problem of a document's `keys` or `when`, `what`, that does not read, at its place: it is read on its own, so
/// its line and column would not be the document's.
fn unread_doing(what: &str, error: &serde_json::Error) -> Problem {
    Problem::new(
        what,
        None,
        Failure::new(
            Code::BadDocument,
            format!(
                "the document's `{what}` does not read: {}",
                without_place(error)
            ),
            KEYS_HINT,
        ),
    )
}

/// What a document's track that does not read is told to do.
const TRACK_HINT: &str = "write each track as {\"clock\": \"<clock>\", \"item\": \"<item>\", \"property\": \"<property>\", \
                          \"keys\": [[<beat>, <value>], ...]}, with \"shape\" for a drawing's shape, or \"node\" in place \
                          of \"item\", and \"ease\" if it needs one; `canvas kinds tracks` gives the fields";

/// What a document's transition that does not read is told to do.
const TRANSITION_HINT: &str = "write each transition as {\"node\": \"<node>\", \"property\": \"page\", \"secs\": \
                               0.4}, or with \"item\" and \"shown\"; `canvas kinds transitions` gives the fields";

/// A document's list `list`, named `what`, each entry read on its own: how many it gives, and those that read, each
/// with its index; and a problem in `problems` for each that does not, at its place, such as `tracks[2]`, or one at
/// `what` for a list that is no list.
fn read_each<T: serde::de::DeserializeOwned>(
    list: Option<&RawValue>,
    what: &str,
    hint: &str,
    problems: &mut Vec<Problem>,
) -> Owned<T> {
    let none = || Owned {
        given: 0,
        read: Vec::new(),
    };
    let Some(list) = list else {
        return none();
    };
    let entries: Vec<&RawValue> = match serde_json::from_str(list.get()) {
        Ok(entries) => entries,
        Err(error) => {
            problems.push(Problem::new(
                what,
                None,
                Failure::new(
                    Code::BadDocument,
                    format!(
                        "the document's `{what}` does not read: {}",
                        without_place(&error)
                    ),
                    hint,
                ),
            ));
            return none();
        }
    };
    let given = entries.len();
    let read = entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, entry)| match serde_json::from_str(entry.get()) {
            Ok(read) => Some((index, read)),
            Err(error) => {
                problems.push(Problem::new(
                    format!("{what}[{index}]"),
                    None,
                    Failure::new(
                        Code::BadDocument,
                        format!("{what}[{index}] does not read: {}", without_place(&error)),
                        hint,
                    ),
                ));
                None
            }
        })
        .collect();
    Owned { given, read }
}

/// A list of a document read each entry on its own ([`read_each`]): how many it gives, and each that reads, with its
/// index among them.
struct Owned<T> {
    given: usize,
    read: Vec<(usize, T)>,
}

/// The problem of a document's `clocks` that does not read, at `clocks`: it is read on its own, so its line and
/// column would not be the document's.
fn unread_clocks(error: &serde_json::Error) -> Problem {
    Problem::new(
        "clocks",
        None,
        Failure::new(
            Code::BadDocument,
            format!(
                "the document's `clocks` does not read: {}",
                without_place(error)
            ),
            "write `clocks` as an object of clock names, each such as {\"tempo\": 90, \"loop\": [0, 16], \
             \"cues\": [{\"every\": 1, \"do\": [{\"send\": \"beat\"}]}]}",
        ),
    )
}

/// The problem of a document or a patch, as `what` names it, that does not read as JSON of its shape, at its line
/// and column.
fn unread(what: &str, hint: &str, error: &serde_json::Error) -> Problem {
    Problem::new(
        format!("line {}, column {}", error.line(), error.column()),
        None,
        Failure::new(
            Code::BadDocument,
            format!("the {what} does not read: {}", without_place(error)),
            hint,
        ),
    )
}

/// The failure of a layout that does not read.
fn unread_layout(error: &serde_json::Error) -> Failure {
    Failure::new(
        Code::BadLayout,
        format!("the layout does not read: {}", without_place(error)),
        LAYOUT_HINT,
    )
}

/// How many bytes `layout` takes in the call, written as the call writes it, which the canvas counts against a
/// layout's cap: the spaces of the document do not count, and a weight counts as it travels, `2` as `2.0`.
fn travelling_len(layout: Option<&Node>) -> Result<usize, Failure> {
    serde_json::to_string(&layout)
        .map(|text| text.len())
        .map_err(|error| {
            Failure::new(
                Code::Internal,
                format!("the layout could not be written for the call: {error}"),
                "this is a bug in this command line: report it with the command",
            )
        })
}

/// The patch in the file at `path`, or on stdin when there is none: its list of changes, or the request without its
/// command and board, `{"changes": [...]}`. Each change is read on its own, and checked as far as that can be told
/// without the board, a put as an item of a document is, its file read as its kind and named by its content's hash;
/// or every problem found, each at its change ([`Failure::patch`]). What needs the board, the canvas checks against
/// it, and answers so as well. A patch past the most a call carries is refused before it is read.
pub fn read_patch(path: Option<&str>, env: &Env) -> Result<Patch, Failure> {
    let text = text_of(path, env, Failure::patch)?;
    let unread_patch =
        |error: serde_json::Error| Failure::patch(vec![unread("patch", PATCH_HINT, &error)]);
    let written: Vec<&RawValue> = if text.trim_start().starts_with('[') {
        serde_json::from_str(&text).map_err(unread_patch)?
    } else {
        serde_json::from_str::<WrittenPatch<'_>>(&text)
            .map_err(unread_patch)?
            .changes
    };
    if written.len() > MAX_PATCH_CHANGES {
        return Err(Failure::patch(vec![Problem::new(
            "changes",
            None,
            Failure::new(
                Code::TooLarge,
                format!(
                    "the patch has {} changes, past the {MAX_PATCH_CHANGES} one patch carries",
                    written.len()
                ),
                "send the rest in a patch of their own, or the whole board with `canvas board apply`",
            ),
        )]));
    }
    let mut changes = Vec::with_capacity(written.len());
    let mut files: Vec<Named> = Vec::new();
    let mut named = HashSet::new();
    let mut problems = Vec::new();
    let mut layouts = 0;
    // The tables the puts carry share one budget, as the canvas reads them in the call, and so do their spans and
    // their drawings.
    let tables = SharedCells::begin();
    for (index, raw) in written.iter().enumerate() {
        let at = format!("changes[{index}]");
        match change(raw.get(), env, &mut layouts) {
            Ok((change, read)) => {
                if let Change::Put(item) = &change {
                    for (hash, kind, path) in read {
                        if named.insert(hash.clone()) {
                            files.push(Named {
                                hash,
                                kind,
                                path,
                                at: at.clone(),
                                item: item.id.clone(),
                                held: None,
                            });
                        }
                    }
                }
                changes.push(change);
            }
            Err((item, failure)) => problems.push(Problem::new(at, item.as_ref(), failure)),
        }
    }
    drop(tables);
    if !problems.is_empty() {
        return Err(Failure::patch(problems));
    }
    Ok(Patch { changes, files })
}

/// A change read and checked, and for a put whose content names files, those files, as [`ItemRead`] gives them.
type ChangeRead = (Change, Vec<(ContentHash, String, String)>);

/// One change, read from its text and checked as far as that can be told without the board; or its problem, with
/// the item it is about where that reads. `layouts` counts the bytes of the patch's layouts read so far, as they
/// travel, which they share ([`check_layouts_len`]).
fn change(text: &str, env: &Env, layouts: &mut usize) -> Result<ChangeRead, (Option<Id>, Failure)> {
    let unread = |error: &serde_json::Error| {
        Failure::new(
            Code::BadDocument,
            format!("the change does not read: {}", without_place(error)),
            PATCH_HINT,
        )
    };
    let ChangeGlance {
        put,
        remove,
        set,
        layout,
        title,
        state,
    } = serde_json::from_str(text).map_err(|error| (None, unread(&error)))?;
    let given: Vec<Key<'_>> = [
        put.map(Key::Put),
        remove.map(Key::Remove),
        set.map(Key::Set),
        layout.map(Key::Layout),
        title.map(Key::Title),
        state.map(|_| Key::State),
    ]
    .into_iter()
    .flatten()
    .collect();
    let [key] = given.as_slice() else {
        let has = if given.is_empty() {
            "none".to_owned()
        } else {
            given
                .iter()
                .map(|key| format!("`{}`", key.name()))
                .collect::<Vec<_>>()
                .join(" and ")
        };
        return Err((
            None,
            Failure::new(
                Code::BadDocument,
                format!(
                    "a change is an object of one key, one of {}, and this one has {has}",
                    Change::NAMES.join(", ")
                ),
                PATCH_HINT,
            ),
        ));
    };
    match *key {
        Key::Put(raw) => {
            let glance: Option<Glance> = serde_json::from_str(raw.get()).ok();
            let ItemRead { item, files } = item(raw.get(), glance.as_ref(), env)
                .map_err(|failure| (glanced_id(glance.as_ref()), failure))?;
            Ok((Change::Put(item), files))
        }
        Key::Remove(raw) => {
            let id = serde_json::from_str(raw.get()).map_err(|error| (None, unread(&error)))?;
            Ok((Change::Remove(id), Vec::new()))
        }
        Key::Set(raw) => {
            let set: ItemSet = serde_json::from_str(raw.get()).map_err(|error| {
                let item = serde_json::from_str::<SetGlance>(raw.get())
                    .ok()
                    .and_then(|glance| Id::new(glance.item?).ok());
                (item, unread(&error))
            })?;
            match set.check() {
                Ok(()) => Ok((Change::Set(set), Vec::new())),
                Err(failure) => Err((Some(set.item), failure)),
            }
        }
        Key::Layout(raw) => {
            let layout: Option<Node> =
                serde_json::from_str(raw.get()).map_err(|error| (None, unread_layout(&error)))?;
            *layouts += travelling_len(layout.as_ref()).map_err(|failure| (None, failure))?;
            check_layouts_len(*layouts).map_err(|failure| (None, failure))?;
            if let Some(layout) = &layout {
                layout.check().map_err(|failure| (None, failure))?;
            }
            Ok((Change::Layout(layout), Vec::new()))
        }
        Key::Title(raw) => {
            let title: String =
                serde_json::from_str(raw.get()).map_err(|error| (None, unread(&error)))?;
            check_label("title", &title).map_err(|failure| (None, failure))?;
            Ok((Change::Title(title), Vec::new()))
        }
        // Read as the canvas reads it, which refuses a name given twice.
        Key::State => {
            let change: Change =
                serde_json::from_str(text).map_err(|error| (None, unread(&error)))?;
            if let Change::State(names) = &change {
                check_state_change(names).map_err(|failure| (None, failure))?;
            }
            Ok((change, Vec::new()))
        }
    }
}

/// The key a change gives, with its text.
#[derive(Clone, Copy)]
enum Key<'a> {
    Put(&'a RawValue),
    Remove(&'a RawValue),
    Set(&'a RawValue),
    Layout(&'a RawValue),
    Title(&'a RawValue),
    /// Read with the whole change, as the canvas reads it.
    State,
}

impl Key<'_> {
    /// The key's name.
    fn name(self) -> &'static str {
        match self {
            Self::Put(_) => "put",
            Self::Remove(_) => "remove",
            Self::Set(_) => "set",
            Self::Layout(_) => "layout",
            Self::Title(_) => "title",
            Self::State => "state",
        }
    }
}

/// One item as it reads: the item, and the files its content names: its own, or a scene's models.
struct ItemRead {
    item: Item,
    /// Each file's content's hash, the kind it was read as, and its path.
    files: Vec<(ContentHash, String, String)>,
}

/// The id a glance at an item found, where it reads as one.
fn glanced_id(glance: Option<&Glance>) -> Option<Id> {
    glance
        .and_then(|glance| glance.id.as_deref())
        .and_then(|id| Id::new(id).ok())
}

/// One item, read from its text, at which `glance` was had, and checked as the canvas checks it, but for what only
/// the canvas can check: an image's pixels, and a content named by its hash. As `item_put` carries it, or, when its
/// content names a file, with that file read as its kind and named by its content's hash, which comes with the
/// kind and the path; a scene's nodes may each name a model's file in place of its hash ([`content::scene_files`]).
fn item(text: &str, glance: Option<&Glance>, env: &Env) -> Result<ItemRead, Failure> {
    let described = glance
        .and_then(|glance| glance.content.as_ref())
        .and_then(ContentGlance::described);
    let unread = |error: &serde_json::Error| {
        content_cap_failure(error).unwrap_or_else(|| {
            Failure::new(
                Code::BadDocument,
                format!("the item does not read: {}", without_place(error)),
                described.map_or_else(|| UNREAD_HINT.to_owned(), described_hint),
            )
        })
    };
    let file = glance
        .and_then(|glance| glance.content.as_ref())
        .and_then(|content| content.file.as_ref());
    let Some(file) = file else {
        let kind = glance
            .and_then(|glance| glance.content.as_ref())
            .and_then(|content| content.kind.as_ref());
        let (item, files): (Item, _) = if kind.is_some_and(|kind| kind == "scene") {
            // The files of its grown content read into it first (M6). A scene's words and nodes are checked then, as
            // the canvas checks them, with a stand-in for each node's model file; then each distinct model file read
            // once, and named by its hash in its node (canvas #22).
            let mut written: serde_json::Value =
                serde_json::from_str(text).map_err(|error| unread(&error))?;
            if let Some(content) = written.get_mut("content") {
                content::inline_files(content, env)?;
            }
            let mut stood_in = written.clone();
            if let Some(content) = stood_in.get_mut("content") {
                content::stand_in_files(content)?;
            }
            let item: Item = serde_json::from_value(stood_in).map_err(|error| unread(&error))?;
            item.check_labels()?;
            item.content.check()?;
            let files = match written.get_mut("content") {
                Some(content) => content::scene_files(content, env)?,
                None => Vec::new(),
            };
            let item = serde_json::from_value(written).map_err(|error| unread(&error))?;
            let files = files
                .into_iter()
                .flat_map(|file| {
                    let beside = file
                        .beside
                        .into_iter()
                        .map(|beside| (beside.hash, content::BESIDE.to_owned(), beside.path));
                    std::iter::once((file.hash, content::MODEL.to_owned(), file.path)).chain(beside)
                })
                .collect();
            (item, files)
        } else if kind.is_some_and(|kind| kind == "sound") {
            // A synth's patch read into it from its file first (canvas #65).
            let mut written: serde_json::Value =
                serde_json::from_str(text).map_err(|error| unread(&error))?;
            if let Some(content) = written.get_mut("content") {
                content::inline_files(content, env)?;
            }
            (
                serde_json::from_value(written).map_err(|error| unread(&error))?,
                Vec::new(),
            )
        } else {
            (
                serde_json::from_str(text).map_err(|error| unread(&error))?,
                Vec::new(),
            )
        };
        item.check_labels()?;
        item.content.check()?;
        item.check_do()?;
        item.check_links()?;
        item.check_live()?;
        item.check_marks()?;
        return Ok(ItemRead { item, files });
    };
    if !file.is_string() {
        return Err(Failure::new(
            Code::BadDocument,
            format!("an item's `file` is a path, as a string, not {file}"),
            UNREAD_HINT,
        ));
    }
    let FileItem {
        id,
        title,
        caption,
        mark,
        marks,
        content:
            FileContent {
                kind,
                file,
                alt,
                label,
                looped,
                volume,
            },
        actions,
        links,
        live,
    } = serde_json::from_str(text).map_err(|error| unread(&error))?;
    // The words first, as the canvas checks them, and before the file is read.
    for (what, words) in [
        ("title", &title),
        ("caption", &caption),
        ("alt", &alt),
        ("label", &label),
    ] {
        if let Some(words) = words {
            check_label(what, words)?;
        }
    }
    if kind != "sound"
        && Content::KINDS.contains(&kind.as_str())
        && (label.is_some() || looped.is_some() || volume.is_some())
    {
        return Err(Failure::new(
            Code::BadDocument,
            format!(
                "`label`, `loop` and `volume` beside a `file` are for a sound, and this item is a {kind}"
            ),
            "leave them out of its content, or name a sound's file",
        ));
    }
    // Said as a document says it: `load` would name the flag that `item put` takes.
    if alt.is_some() && kind != "image" && Content::KINDS.contains(&kind.as_str()) {
        return Err(Failure::new(
            Code::BadDocument,
            format!("`alt` is for an image, and this item is a {kind}"),
            "leave `alt` out of its content, or name an image",
        ));
    }
    let failed = |failure: Failure| {
        if failure.code == Code::BadArguments {
            Failure {
                code: Code::BadDocument,
                ..failure
            }
        } else {
            failure
        }
    };
    // A sound's file is named by its hash as the item's own field, beside the sound's other fields (canvas #30); and an
    // image's file is read as its own bytes, up to the cap of a content put in parts, as the command line puts one past
    // what a call carries in parts (canvas #60).
    let (loaded, hash) = if kind == "sound" || kind == "image" {
        let bytes =
            content::load_stored(&kind, Some(&file), alt.as_deref(), env).map_err(failed)?;
        (None, ContentHash::of(&bytes))
    } else {
        let loaded = content::load(&kind, Some(&file), alt.as_deref(), env).map_err(failed)?;
        let hash = ContentHash::of(&loaded.stored().map_err(failed)?);
        (Some(loaded), hash)
    };
    let named = Kind::named(&kind).ok_or_else(|| {
        Failure::new(
            Code::Internal,
            format!("this command line reads the kind `{kind}` and cannot name it"),
            "this is a bug in the command line: report it with the command",
        )
    })?;
    let item = Item {
        id,
        title,
        caption,
        mark,
        marks,
        content: if named == Kind::Sound {
            Content::Sound(Sound {
                source: SoundSource::Stored(hash.clone()),
                label,
                looped: looped.unwrap_or(false),
                volume,
            })
        } else {
            Content::Stored {
                kind: named,
                hash: hash.clone(),
                alt,
            }
        },
        actions,
        links,
        live,
    };
    item.content.check()?;
    item.check_do()?;
    item.check_links()?;
    // The spans of a styled text read from its file name links of the item, as the canvas checks a stored one's.
    if let Some(Content::Styled { spans }) = &loaded {
        check_span_links(spans, &item.links)?;
    }
    item.check_live()?;
    item.check_marks()?;
    Ok(ItemRead {
        item,
        files: vec![(hash, kind, file)],
    })
}

/// A board's document as `canvas board get --document` writes it (canvas #93): what [`read`] reads back, each field
/// left out as a document leaves it out when it has none, and each written in the order a document is: its title
/// first, its items, then its layout and the rest.
#[derive(Debug, Serialize)]
pub struct BoardDocument {
    title: String,
    items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout: Option<Node>,
    #[serde(skip_serializing_if = "State::is_empty")]
    state: State,
    #[serde(skip_serializing_if = "Keys::is_empty")]
    keys: Keys,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    when: Vec<When>,
    #[serde(skip_serializing_if = "Clocks::is_empty")]
    clocks: Clocks,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tracks: Vec<Track>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    transitions: Vec<Transition>,
}

/// The fields of a board as `board_get` answers it, each a field of [`Board`], whose every field [`of_board`] names.
pub const BOARD_FIELDS: [&str; 13] = [
    "board",
    "session",
    "title",
    "revision",
    "layout",
    "items",
    "state",
    "keys",
    "when",
    "clocks",
    "tracks",
    "transitions",
    "sound",
];

/// The board a `board_get` answer's `result` gives, read for its document ([`of_board`]) (canvas #93). An answer is
/// read leniently, as a canvas of a newer build may say more; but a field of the board that this command line does not
/// know would be left out of the board's document, and taken off the board by its apply: such a board is refused.
pub fn board_of(result: serde_json::Value) -> Result<Board, Failure> {
    let unknown = result.as_object().and_then(|fields| {
        fields
            .keys()
            .find(|name| !BOARD_FIELDS.contains(&name.as_str()))
    });
    if let Some(unknown) = unknown {
        return Err(Failure::new(
            Code::Internal,
            format!(
                "the canvas answered the board with `{unknown}`, which this command line does not know: its document \
                 would leave it out, and an apply of the document take it off the board"
            ),
            "the canvas is of a newer build than this command line: use the canvas command from the build the \
             running canvas came from",
        ));
    }
    crate::client::read_answer("board_get", result)
}

/// `board`, as `board_get` answers it, written as the document `canvas board apply` takes (canvas #93): its title, its
/// items as they were put, each content the store holds named by its kind and hash ([`HeldItem::into_put`]), its
/// layout, and the state, keys, whens, clocks, tracks and transitions its document gives. Its id, its session, its
/// revision and how its sound stands are no part of a document. Applied to the board as it is, it makes no revision.
pub fn of_board(board: Board) -> Result<BoardDocument, Failure> {
    let Board {
        board: _,
        session: _,
        title,
        revision: _,
        layout,
        items,
        state,
        keys,
        when,
        clocks,
        tracks,
        transitions,
        sound: _,
    } = board;
    Ok(BoardDocument {
        title,
        items: items
            .into_iter()
            .map(HeldItem::into_put)
            .collect::<Result<_, _>>()?,
        layout,
        state,
        keys,
        when,
        clocks,
        tracks,
        transitions,
    })
}

/// What `error` says, without where in its text it is: a document's item and its layout are read on their own, so
/// their line and column would not be the document's.
fn without_place(error: &serde_json::Error) -> String {
    let said = error.to_string();
    let place = format!(" at line {} column {}", error.line(), error.column());
    said.strip_suffix(&place)
        .map_or_else(|| said.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;

    /// What the command line takes for a PNG: its signature, which is all it looks at. The canvas decodes it.
    fn png() -> Vec<u8> {
        b"\x89PNG\r\n\x1a\nnot really".to_vec()
    }

    fn env() -> Env {
        Env::new([] as [(&str, &str); 0], None)
    }

    /// The document `json`, in a file of its own in `dir`, read.
    fn read_in(dir: &TestDir, json: &str) -> Result<Document, Failure> {
        let path = dir.join("board.json");
        std::fs::write(&path, json).unwrap();
        read(Some(path.to_str().unwrap()), &env())
    }

    #[test]
    fn a_styled_texts_links_are_checked_inline_and_from_a_file_and_refused_on_other_kinds() {
        let dir = TestDir::new("document-links");
        let spans = dir.join("spans.json");
        std::fs::write(
            &spans,
            r#"{"spans": [{"text": "see "}, {"text": "the plan", "link": "plan"}]}"#,
        )
        .unwrap();
        let spans = spans.display();
        let good = format!(
            r#"{{"state": {{"seen": false}}, "items": [
                {{"id": "inline", "links": {{"plan": [{{"set": {{"seen": true}}}}, {{"send": "plan"}}]}},
                  "content": {{"kind": "styled", "spans": [{{"text": "the plan", "link": "plan"}}]}}}},
                {{"id": "filed", "links": {{"plan": []}}, "content": {{"kind": "styled", "file": "{spans}"}}}}
            ]}}"#
        );
        let bad = format!(
            r#"{{"state": {{"seen": false}}, "items": [
                {{"id": "filed", "content": {{"kind": "styled", "file": "{spans}"}}}},
                {{"id": "text", "links": {{"plan": []}}, "content": {{"kind": "text", "text": "a"}}}},
                {{"id": "unset", "links": {{"plan": [{{"toggle": "gone"}}]}},
                  "content": {{"kind": "styled", "spans": [{{"text": "a", "link": "plan"}}]}}}}
            ]}}"#
        );

        let read = read_in(&dir, &good).unwrap();
        let refused = read_in(&dir, &bad).unwrap_err();

        assert_eq!(
            read.items[0].links.get("plan").map(<[Action]>::len),
            Some(2)
        );
        assert!(read.items[1].links.has("plan"));
        let told: Vec<(&str, Code, &str)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code, problem.message.as_str()))
            .collect();
        assert_eq!(told.len(), 3, "{told:?}");
        assert_eq!((told[0].0, told[0].1), ("items[0]", Code::BadContent));
        assert!(
            told[0]
                .2
                .contains("`content.spans[1].link` names the link `plan`"),
            "{}",
            told[0].2
        );
        assert_eq!((told[1].0, told[1].1), ("items[1]", Code::BadContent));
        assert!(
            told[1].2.contains("a text takes no `links`"),
            "{}",
            told[1].2
        );
        assert_eq!(told[2].1, Code::NoSuchState);
        assert!(
            told[2].0.starts_with("items[2].links.plan[0]"),
            "{}",
            told[2].0
        );
    }

    #[test]
    fn by_hash_names_each_styled_text_and_code_view_by_its_hash_and_holds_its_bytes_once() {
        let mut document = read_text(
            r#"{"items": [
                {"id": "a", "content": {"kind": "code", "lines": ["fn main() {}"]}},
                {"id": "b", "content": {"kind": "code", "lines": ["fn main() {}"]}},
                {"id": "c", "links": {"go": []}, "content": {"kind": "styled", "spans": [{"text": "go", "link": "go"}]}},
                {"id": "d", "content": {"kind": "text", "text": "stays"}}
            ]}"#,
            &env(),
        )
        .unwrap();

        by_hash(&mut document).unwrap();

        let code = br#"{"lines":["fn main() {}"]}"#;
        let styled = br#"{"spans":[{"text":"go","link":"go"}]}"#;
        let hashes: Vec<Option<(Kind, ContentHash)>> = document
            .items
            .iter()
            .map(|item| match &item.content {
                Content::Stored { kind, hash, .. } => Some((*kind, hash.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            hashes,
            [
                Some((Kind::Code, ContentHash::of(code))),
                Some((Kind::Code, ContentHash::of(code))),
                Some((Kind::Styled, ContentHash::of(styled))),
                None
            ]
        );
        assert_eq!(document.files.len(), 2, "the same view is held once");
        assert_eq!(document.files[0].stored(&env()).unwrap(), code);
        assert_eq!(document.files[1].stored(&env()).unwrap(), styled);
        assert_eq!(
            (
                document.files[1].at.as_str(),
                document.files[1].item.as_str()
            ),
            ("items[2]", "c")
        );
    }

    #[test]
    fn a_document_reads_with_its_files_named_by_their_hashes_each_once() {
        let dir = TestDir::new("document-read");
        let figure = dir.join("figure.png");
        std::fs::write(&figure, png()).unwrap();
        let notes = dir.join("notes.csv");
        std::fs::write(&notes, "name,n\nleft,1\n").unwrap();
        let json = format!(
            r#"{{"title": "Review", "items": [
                {{"id": "intro", "content": {{"kind": "text", "text": "Hello"}}}},
                {{"id": "fig", "caption": "the figure", "content": {{"kind": "image", "file": "{figure}", "alt": "red"}}}},
                {{"id": "again", "content": {{"kind": "image", "file": "{figure}"}}}},
                {{"id": "numbers", "content": {{"kind": "table", "file": "{notes}"}}}}
            ], "layout": {{"row": [{{"item": "intro"}}, {{"item": "fig"}}]}}}}"#,
            figure = figure.display(),
            notes = notes.display(),
        );

        let document = read_in(&dir, &json).unwrap();

        assert_eq!(document.title.as_deref(), Some("Review"));
        let png_hash = ContentHash::of(&png());
        let Content::Stored { kind, hash, alt } = &document.items[1].content else {
            panic!("{:?}", document.items[1])
        };
        assert_eq!(
            (*kind, hash, alt.as_deref()),
            (Kind::Image, &png_hash, Some("red"))
        );
        assert_eq!(document.items[1].caption.as_deref(), Some("the figure"));
        assert_eq!(
            document.items[0].content,
            Content::Text {
                text: "Hello".into()
            }
        );
        let files: Vec<(&str, &str)> = document
            .files
            .iter()
            .map(|file| (file.at.as_str(), file.item.as_str()))
            .collect();
        assert_eq!(
            files,
            [("items[1]", "fig"), ("items[3]", "numbers")],
            "each file once"
        );
        // A table from CSV is named as `item put` keeps it: the JSON of its columns and rows.
        let table = Content::Table {
            columns: vec!["name".into(), "n".into()],
            rows: vec![vec![
                symbios_canvas_protocol::Cell::Text("left".into()),
                symbios_canvas_protocol::Cell::Text("1".into()),
            ]],
        };
        assert_eq!(
            document.files[1].hash,
            ContentHash::of(&table.stored().unwrap())
        );
        assert!(document.layout.is_some());
        assert_eq!(document.files[0].stored(&env()).unwrap(), png());
    }

    #[test]
    fn a_documents_styled_texts_and_code_views_are_checked_as_the_canvas_checks_them_inline_or_from_a_file()
     {
        let dir = TestDir::new("document-styled");
        let view = dir.join("view.json");
        // A code view as a file holds it, with a byte order mark and its defaults written out.
        std::fs::write(
            &view,
            "\u{feff}{\"lines\": [\"fn main() {\", {\"text\": \"}\"}], \"first\": 1, \"diff\": false, \"marks\": [{\"line\": 2}]}",
        )
        .unwrap();
        let words = dir.join("words.json");
        std::fs::write(&words, r#"{"spans": [{"text": "red", "color": "red"}]}"#).unwrap();
        let bad = dir.join("bad.json");
        std::fs::write(&bad, r#"{"lines": ["a\nb"]}"#).unwrap();
        let json = format!(
            r#"{{"items": [
                {{"id": "words", "content": {{"kind": "styled", "spans": [{{"text": "a", "color": "teal"}}]}}}},
                {{"id": "view", "content": {{"kind": "code", "file": "{view}"}}, "do": [{{"send": "looked"}}]}},
                {{"id": "said", "content": {{"kind": "styled", "file": "{words}"}}}},
                {{"id": "diff", "content": {{"kind": "code", "diff": true, "lines": [{{"text": "x", "change": "added"}}]}}}}
            ]}}"#,
            view = view.display(),
            words = words.display(),
        );
        let wrong = format!(
            r#"{{"items": [
                {{"id": "colour", "content": {{"kind": "styled", "spans": [{{"text": "a", "color": "rouge"}}]}}}},
                {{"id": "ends", "content": {{"kind": "code", "file": "{bad}"}}}},
                {{"id": "outside", "content": {{"kind": "code", "lines": [{{"text": "x", "old": 3}}]}}}},
                {{"id": "marked", "marks": [{{"at": [1, 1]}}], "content": {{"kind": "code", "lines": ["x"]}}}},
                {{"id": "linked", "content": {{"kind": "styled", "spans": [{{"text": "a", "link": "go"}}]}}}},
                {{"id": "unread", "content": {{"kind": "styled", "spans": [{{"text": "a", "colour": "red"}}]}}}},
                {{"id": "long", "content": {{"kind": "code", "lines": [{lines}]}}}}
            ]}}"#,
            bad = bad.display(),
            lines = vec![r#""x""#; symbios_canvas_protocol::MAX_CODE_LINES + 1].join(","),
        );

        let document = read_in(&dir, &json).unwrap();
        let refused = read_in(&dir, &wrong).unwrap_err();

        assert_eq!(document.items.len(), 4);
        assert!(
            matches!(&document.items[0].content, Content::Styled { spans } if spans.len() == 1)
        );
        // A file is read as its kind and named by the hash of the bytes the canvas keeps: its defaults left out, as a
        // view read in a call is kept, so that the two name it alike.
        let inline: Content = serde_json::from_value(serde_json::json!({
            "kind": "code", "lines": ["fn main() {", "}"], "marks": [{"line": 2}]
        }))
        .unwrap();
        let kept = inline.stored().unwrap();
        assert_eq!(
            std::str::from_utf8(&kept).unwrap(),
            r#"{"lines":["fn main() {","}"],"marks":[{"line":2}]}"#
        );
        let Content::Stored { kind, hash, .. } = &document.items[1].content else {
            panic!("{:?}", document.items[1])
        };
        assert_eq!((*kind, hash), (Kind::Code, &ContentHash::of(&kept)));
        assert_eq!(document.files[0].stored(&env()).unwrap(), kept.into_owned());
        assert_eq!(document.files[1].kind, "styled");
        let told: Vec<(&str, Code)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            told,
            [
                ("items[0]", Code::BadContent),
                ("items[1]", Code::BadContent),
                ("items[2]", Code::BadContent),
                ("items[3]", Code::BadContent),
                ("items[4]", Code::BadContent),
                ("items[5]", Code::BadDocument),
                ("items[6]", Code::TooLarge),
            ]
        );
        let said: Vec<&str> = refused
            .problems
            .iter()
            .map(|problem| problem.message.as_str())
            .collect();
        assert!(
            said[0].contains("`spans[0].color` is \"rouge\""),
            "{}",
            said[0]
        );
        assert!(
            said[1].contains("`lines[0]` holds a line end"),
            "{}",
            said[1]
        );
        assert!(said[2].contains("only a diff's lines have"), "{}", said[2]);
        assert!(
            refused.problems[3].hint.contains("go inside its content"),
            "{}",
            refused.problems[3].hint
        );
        assert!(
            said[4].contains(
                "`content.spans[0].link` names the link `go`, and the item's `links` have none"
            ),
            "{}",
            said[4]
        );
        assert!(said[5].contains("colour"), "{}", said[5]);
        assert!(said[6].contains("at most 20000 lines"), "{}", said[6]);
    }

    #[test]
    fn styled_texts_and_code_views_from_files_travel_by_their_hashes_and_take_nothing_of_the_calls_spans()
     {
        let dir = TestDir::new("document-spans");
        let more_than_half = symbios_canvas_protocol::MAX_SPANS / 2 + 1;
        let spans =
            |words: &str| vec![format!(r#"{{"text":"{words}"}}"#); more_than_half].join(",");
        let first = dir.join("first.json");
        std::fs::write(&first, format!(r#"{{"lines": [[{}]]}}"#, spans("a"))).unwrap();
        let second = dir.join("second.json");
        std::fs::write(&second, format!(r#"{{"lines": [[{}]]}}"#, spans("b"))).unwrap();
        let words = dir.join("words.json");
        std::fs::write(&words, format!(r#"{{"spans": [{}]}}"#, spans("c"))).unwrap();
        let inline = |id: &str| {
            format!(
                r#"{{"id": "{id}", "content": {{"kind": "styled", "spans": [{}]}}}}"#,
                spans("d")
            )
        };
        let from_files = format!(
            r#"{{"id": "first", "content": {{"kind": "code", "file": "{}"}}}},
                {{"id": "second", "content": {{"kind": "code", "file": "{}"}}}},
                {{"id": "words", "content": {{"kind": "styled", "file": "{}"}}}}"#,
            first.display(),
            second.display(),
            words.display(),
        );

        // Three files of more than half the cap each, and one inline of as many: the call's budget is the inline's.
        let fits = read_in(
            &dir,
            &format!(r#"{{"items": [{from_files}, {}]}}"#, inline("one")),
        );
        // Two inline past the cap together are still refused, at the second.
        let past = read_in(
            &dir,
            &format!(
                r#"{{"items": [{from_files}, {}, {}]}}"#,
                inline("one"),
                inline("two")
            ),
        )
        .unwrap_err();
        // A patch's puts alike.
        let put = |id: &str, kind: &str, path: &std::path::Path| {
            format!(
                r#"{{"put": {{"id": "{id}", "content": {{"kind": "{kind}", "file": "{}"}}}}}}"#,
                path.display()
            )
        };
        let patch = patch_in(
            &dir,
            &format!(
                "[{}, {}, {}]",
                put("first", "code", &first),
                put("second", "code", &second),
                put("words", "styled", &words)
            ),
        );

        let fits = fits.unwrap();
        assert_eq!(fits.files.len(), 3);
        assert!(
            fits.items[..3]
                .iter()
                .all(|item| matches!(item.content, Content::Stored { .. })),
            "{:?}",
            fits.files
        );
        assert_eq!(
            past.problems
                .iter()
                .map(|problem| (problem.at.as_str(), problem.code))
                .collect::<Vec<_>>(),
            [("items[4]", Code::TooLarge)]
        );
        assert!(
            past.problems[0]
                .message
                .starts_with("the styled texts and code views one call carries hold at most"),
            "{}",
            past.problems[0].message
        );
        assert_eq!(patch.unwrap().files.len(), 3);
    }

    #[test]
    fn a_file_not_on_disk_read_again_to_be_sent_is_said_to_give_its_content_once() {
        let named = |kind: &str, path: &str| Named {
            hash: ContentHash::of(b"what it gave first"),
            kind: kind.into(),
            path: path.into(),
            at: "items[0]".into(),
            item: Id::new("piped").unwrap(),
            held: None,
        };
        let dir = TestDir::new("document-once");
        let changed = dir.join("changed.txt");
        std::fs::write(&changed, "what it holds now").unwrap();

        // A device gives nothing now, as a pipe read to its end does: as a text it reads and differs, and as an
        // image it does not read.
        let text = named("text", "/dev/null").stored(&env()).unwrap_err();
        let image = named("image", "/dev/null").stored(&env()).unwrap_err();
        let file = named("text", changed.to_str().unwrap())
            .stored(&env())
            .unwrap_err();

        for problem in [&text, &image] {
            assert_eq!(
                (
                    problem.at.as_str(),
                    problem.item.as_ref().map(Id::as_str),
                    problem.code
                ),
                ("items[0]", Some("piped"), Code::Io)
            );
            assert!(
                problem
                    .message
                    .starts_with("/dev/null is not a file on disk, and gave its content once"),
                "{}",
                problem.message
            );
            assert_eq!(problem.hint, "write it to a file first, and name that file");
        }
        assert!(
            file.message.ends_with("changed while the command read it"),
            "{}",
            file.message
        );
    }

    #[test]
    fn every_problem_of_a_document_is_found_each_at_its_place() {
        let dir = TestDir::new("document-problems");
        let bad = dir.join("bad.csv");
        std::fs::write(&bad, "a,b\n1\n").unwrap();
        let json = format!(
            r#"{{"items": [
                {{"id": "fine", "content": {{"kind": "text", "text": "ok"}}}},
                {{"id": "gone", "content": {{"kind": "image", "file": "{gone}"}}}},
                {{"id": "mixed", "content": {{"kind": "text", "file": "{bad}", "text": "both"}}}},
                {{"id": "csv", "content": {{"kind": "table", "file": "{bad}"}}}},
                {{"id": "shape", "content": {{"kind": "chart", "file": "{bad}"}}}},
                {{"id": "odd", "colour": "red", "content": {{"kind": "text", "text": "x"}}}},
                {{"id": "a b", "content": {{"kind": "text", "text": "x"}}}},
                {{"id": "number", "content": {{"kind": "text", "file": 7}}}}
            ], "layout": {{"row": []}}}}"#,
            gone = dir.join("gone.png").display(),
            bad = bad.display(),
        );

        let failure = read_in(&dir, &json).unwrap_err();

        assert_eq!(failure.code, Code::BadDocument);
        let found: Vec<(&str, Option<&str>, Code)> = failure
            .problems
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
            found,
            [
                ("items[1]", Some("gone"), Code::Io),
                ("items[2]", Some("mixed"), Code::BadDocument),
                ("items[3]", Some("csv"), Code::BadContent),
                ("items[4]", Some("shape"), Code::BadDocument),
                ("items[5]", Some("odd"), Code::BadDocument),
                ("items[6]", None, Code::BadDocument),
                ("items[7]", Some("number"), Code::BadDocument),
                ("layout", None, Code::BadLayout),
            ]
        );
        assert!(
            failure.problems[1].message.contains("unknown field `text`"),
            "{}",
            failure.problems[1].message
        );
        assert!(
            failure.problems[4].message.contains("colour"),
            "{}",
            failure.problems[4].message
        );
        assert!(
            !failure.problems[4].message.contains(" at line "),
            "{}",
            failure.problems[4].message
        );
    }

    #[test]
    fn a_document_is_checked_whole_as_the_canvas_checks_it() {
        let dir = TestDir::new("document-whole");
        let figure = dir.join("figure.png");
        std::fs::write(&figure, png()).unwrap();
        let long = "x".repeat(symbios_canvas_protocol::MAX_LABEL_BYTES + 1);
        let json = format!(
            r#"{{"title": "{long}", "items": [
                {{"id": "fig", "content": {{"kind": "image", "file": "{figure}"}}}},
                {{"id": "fig", "content": {{"kind": "text", "text": "twice"}}}},
                {{"id": "rows", "content": {{"kind": "table", "columns": ["a", "b"], "rows": [[1]]}}}},
                {{"id": "said", "caption": "{long}", "content": {{"kind": "image", "file": "{gone}"}}}},
                {{"id": "pic", "content": {{"kind": "image", "image": "aGVsbG8="}}}},
                {{"id": "words", "content": {{"kind": "image", "file": "{figure}", "alt": "{long}"}}}},
                {{"id": "note", "content": {{"kind": "text", "file": "{figure}", "alt": "a note"}}}}
            ], "layout": {{"row": [{{"item": "fig"}}, {{"item": "legend"}}]}}}}"#,
            figure = figure.display(),
            gone = dir.join("gone.png").display(),
        );

        let failure = read_in(&dir, &json).unwrap_err();

        let found: Vec<(&str, Option<&str>, Code)> = failure
            .problems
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
            found,
            [
                ("title", None, Code::TooLarge),
                ("items[1]", Some("fig"), Code::BadDocument),
                ("items[2]", Some("rows"), Code::BadContent),
                // The caption, before the file, which is not there either.
                ("items[3]", Some("said"), Code::TooLarge),
                ("items[4]", Some("pic"), Code::BadContent),
                ("items[5]", Some("words"), Code::TooLarge),
                ("items[6]", Some("note"), Code::BadDocument),
                ("layout", None, Code::BadLayout),
            ]
        );
        assert_eq!(
            failure.problems[1].message,
            "the id `fig` is given to items[0] already"
        );
        assert!(
            failure.problems[5].message.starts_with("the alt holds"),
            "{}",
            failure.problems[5].message
        );
        // A document's words, not the flags of `item put`.
        assert_eq!(
            (
                failure.problems[6].message.as_str(),
                failure.problems[6].hint.as_str()
            ),
            (
                "`alt` is for an image, and this item is a text",
                "leave `alt` out of its content, or name an image"
            )
        );
        assert!(
            failure.problems[7].message.contains("`legend`"),
            "{}",
            failure.problems[7].message
        );
    }

    #[test]
    fn the_tables_a_document_carries_share_the_canvass_budget_and_its_layout_keeps_to_a_layouts_length()
     {
        let dir = TestDir::new("document-caps");
        let csv = dir.join("big.csv");
        // A file's table travels by its hash, and takes nothing of the budget.
        std::fs::write(
            &csv,
            format!(
                "n\n{}",
                "1\n".repeat(symbios_canvas_protocol::MAX_TABLE_CELLS / 2 - 1)
            ),
        )
        .unwrap();
        let quarter = symbios_canvas_protocol::MAX_TABLE_CELLS / 4;
        let table = |id: &str, rows: usize| {
            format!(
                r#"{{"id": "{id}", "content": {{"kind": "table", "columns": ["n"], "rows": [{}]}}}}"#,
                vec!["[0]"; rows].join(",")
            )
        };
        // 90,000 items in a column: 1,170,012 bytes as the layout travels.
        let json = format!(
            r#"{{"items": [{{"id": "file", "content": {{"kind": "table", "file": "{csv}"}}}}, {}, {}, {}], "layout": {{"column": [{}]}}}}"#,
            table("a", quarter),
            table("b", quarter),
            table("c", 1),
            vec![r#"{"item":"a"}"#; 90_000].join(","),
            csv = csv.display(),
        );

        let failure = read_in(&dir, &json).unwrap_err();

        let found: Vec<(&str, Code)> = failure
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            found,
            [("items[3]", Code::TooLarge), ("layout", Code::TooLarge)]
        );
        assert!(
            failure.problems[0]
                .message
                .starts_with("the tables one call carries hold at most"),
            "{}",
            failure.problems[0].message
        );
        assert!(
            failure.problems[1].message.contains("holds 1170012 bytes")
                && failure.problems[1].hint.starts_with("lay out fewer items"),
            "{:?}",
            failure.problems[1]
        );
        // The budget is the document's alone: a document read after it has the whole of it.
        assert!(
            read_in(
                &dir,
                &format!(r#"{{"items": [{}]}}"#, table("a", quarter * 2))
            )
            .is_ok()
        );
    }

    #[test]
    fn a_document_that_does_not_read_says_where_and_one_that_is_not_json_or_too_large_is_refused() {
        let dir = TestDir::new("document-unread");

        let unread = read_in(&dir, "{\"title\": \"x\",\n \"colour\": 1}").unwrap_err();
        let not_utf8 = {
            let path = dir.join("latin.json");
            std::fs::write(&path, b"{\"title\": \"caf\xe9\"}").unwrap();
            read(Some(path.to_str().unwrap()), &env()).unwrap_err()
        };
        let empty = read_in(&dir, "{}").unwrap();
        let table = read_in(
            &dir,
            &format!(
                r#"{{"items": [{{"id": "t", "content": {{"kind": "table", "columns": ["n"], "rows": [{}]}}}}]}}"#,
                vec!["[0]"; symbios_canvas_protocol::MAX_TABLE_CELLS].join(",")
            ),
        )
        .unwrap_err();

        assert_eq!(unread.code, Code::BadDocument);
        assert_eq!(unread.problems[0].at, "line 2, column 9");
        assert!(
            unread.problems[0].message.contains("colour"),
            "{}",
            unread.problems[0].message
        );
        assert_eq!(not_utf8.code, Code::BadDocument);
        // Placed as a document that does not read is: the `é` written in Latin-1 is the 15th byte.
        assert_eq!(not_utf8.problems[0].at, "line 1, column 15");
        assert_eq!(not_utf8.problems.len(), 1);
        assert_eq!(
            empty,
            Document {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                files: vec![]
            }
        );
        assert_eq!(table.problems[0].code, Code::TooLarge);
    }

    #[test]
    fn a_documents_state_reads_with_its_starting_values_as_typed() {
        let dir = TestDir::new("document-state");

        let document = read_in(
            &dir,
            r#"{"title": "Song", "state": {"key": "Am", "bpm": 90, "swing": 0.5, "playing": false}}"#,
        )
        .unwrap();

        let id = |name: &str| Id::new(name).unwrap();
        assert_eq!(
            document.state,
            State::from([
                (id("bpm"), StateValue::Number(90.0)),
                (id("key"), StateValue::Text("Am".into())),
                (id("playing"), StateValue::Bool(false)),
                (id("swing"), StateValue::Number(0.5)),
            ])
        );
        assert_eq!(
            serde_json::to_value(&document.state).unwrap(),
            serde_json::json!({"bpm": 90, "key": "Am", "playing": false, "swing": 0.5}),
            "a whole number travels as it was written"
        );
        assert!(read_in(&dir, "{}").unwrap().state.is_empty());
    }

    #[test]
    fn every_problem_of_a_documents_state_is_found_each_at_its_place_after_the_rest() {
        let dir = TestDir::new("document-state-problems");
        let long = "w".repeat(symbios_canvas_protocol::MAX_STATE_TEXT_BYTES + 1);

        let failure = read_in(
            &dir,
            &format!(
                r#"{{"state": {{"bpm": 90, "a b": 1, "key": "{long}", "mode": null, "list": [1], "map": {{}},
                    "bpm": 120}}, "items": [{{"id": "a", "content": {{"kind": "text", "text": ""}}}},
                    {{"id": "a", "content": {{"kind": "text", "text": ""}}}}]}}"#
            ),
        )
        .unwrap_err();
        let not_an_object = read_in(&dir, r#"{"state": [["bpm", 90]]}"#).unwrap_err();
        let strings = read_in(&dir, r#"{"state": "bpm=90"}"#).unwrap_err();
        let names: Vec<String> = (0..=symbios_canvas_protocol::MAX_STATE_NAMES)
            .map(|n| format!(r#""n{n}": {n}"#))
            .collect();
        let too_many =
            read_in(&dir, &format!(r#"{{"state": {{{}}}}}"#, names.join(", "))).unwrap_err();

        assert_eq!(failure.code, Code::BadDocument);
        assert_eq!(
            places(&failure),
            [
                ("items[1]", Some("a"), Code::BadDocument),
                ("state", None, Code::BadId),
                ("state.key", None, Code::TooLarge),
                ("state.list", None, Code::BadDocument),
                ("state.map", None, Code::BadDocument),
                ("state.mode", None, Code::BadDocument),
                ("state.bpm", None, Code::BadDocument),
            ]
        );
        assert!(
            failure.problems[1].message.contains("`a b`"),
            "{}",
            failure.problems[1].message
        );
        assert!(
            failure.problems[5].message.starts_with("`mode` is null"),
            "{}",
            failure.problems[5].message
        );
        assert_eq!(
            failure.problems[6].message,
            "`bpm` is declared twice in `state`"
        );
        for refused in [&not_an_object, &strings] {
            assert_eq!(places(refused), [("state", None, Code::BadDocument)]);
        }
        // A state of null is none, as the canvas reads it.
        assert!(
            read_in(&dir, r#"{"state": null}"#)
                .unwrap()
                .state
                .is_empty()
        );
        assert_eq!(places(&too_many), [("state", None, Code::TooLarge)]);
    }

    #[test]
    fn a_documents_controls_show_values_its_state_declares_each_at_its_place_after_the_rest() {
        let dir = TestDir::new("document-controls");

        let failure = read_in(
            &dir,
            r#"{"state": {"bpm": 90, "on": "yes", "mode": null}, "items": [
                {"id": "tempo", "content": {"kind": "slider", "value": "bpm", "min": 40, "max": 200}},
                {"id": "loop", "content": {"kind": "toggle", "value": "on"}},
                {"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}},
                {"id": "pick", "content": {"kind": "choice", "value": "mode", "options": ["a", "b"]}},
                {"id": "bad", "content": {"kind": "slider", "value": "nothing", "min": 1, "max": 0}},
                {"id": "key", "content": {"kind": "choice", "value": "bpm", "options": ["C", "D"]}}
            ]}"#,
        )
        .unwrap_err();
        let unread = read_in(
            &dir,
            r#"{"state": [1], "items": [{"id": "go", "content": {"kind": "button", "label": "Go", "value": "n"}}]}"#,
        )
        .unwrap_err();
        let read = read_in(
            &dir,
            r#"{"state": {"n": 0}, "items": [{"id": "go", "content": {"kind": "button", "label": "Go", "value": "n"}}]}"#,
        )
        .unwrap();

        // A control with a problem of its own, and one that shows a value whose starting value does not read, are
        // not checked against the state.
        assert_eq!(
            places(&failure),
            [
                ("items[4]", Some("bad"), Code::BadContent),
                ("state.mode", None, Code::BadDocument),
                ("items[1].content.value", Some("loop"), Code::BadDocument),
                ("items[2].content.value", Some("go"), Code::NoSuchState),
                ("items[5].content.value", Some("key"), Code::BadDocument),
            ]
        );
        assert_eq!(
            failure.problems[2].message,
            "the toggle control shows `on`, which is text, and a toggle control shows true or false"
        );
        assert!(
            failure.problems[4]
                .message
                .ends_with("this choice shows text, as its options are"),
            "{}",
            failure.problems[4].message
        );
        // A state that does not read says nothing of the names it declares.
        assert_eq!(places(&unread), [("state", None, Code::BadDocument)]);
        assert!(matches!(read.items[0].content, Content::Control(_)));
        assert!(read.files.is_empty());
    }

    #[test]
    fn a_documents_pages_turn_on_numbers_its_state_declares_each_told_at_the_layout_after_the_controls()
     {
        let dir = TestDir::new("document-pages");
        let items = r#""items": [
            {"id": "one", "content": {"kind": "text", "text": "one"}},
            {"id": "two", "content": {"kind": "text", "text": "two"}},
            {"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}}
        ]"#;

        let failure = read_in(
            &dir,
            &format!(
                r#"{{"state": {{"mood": "calm", "broken": null}}, {items}, "layout": {{"column": [
                    {{"pages": [{{"item": "one"}}], "page": "slide"}},
                    {{"layers": [{{"pages": [{{"item": "two"}}], "page": "mood"}}]}},
                    {{"pages": [{{"item": "go"}}], "page": "broken"}}
                ]}}}}"#
            ),
        )
        .unwrap_err();
        let read = read_in(
            &dir,
            &format!(
                r#"{{"state": {{"slide": 0, "presses": 0}}, {items}, "layout": {{"pages": [{{"item": "one"}},
                    {{"item": "two"}}], "page": "slide", "id": "deck"}}}}"#
            ),
        )
        .unwrap();

        // A name whose starting value does not read is a problem of its own, and not told again.
        assert_eq!(
            places(&failure),
            [
                ("state.broken", None, Code::BadDocument),
                ("items[2].content.value", Some("go"), Code::NoSuchState),
                ("layout", None, Code::NoSuchState),
                ("layout", None, Code::BadDocument),
            ]
        );
        assert_eq!(
            failure.problems[2].message,
            "the pages node at layout.column[0] turns on `slide`, which the board's state does not declare"
        );
        assert_eq!(
            failure.problems[3].message,
            "the pages node at layout.column[1].layers[0] turns on `mood`, which is text, and a pages node turns on \
             a number"
        );
        assert!(read.layout.is_some_and(|layout| layout.id.is_some()));
    }

    #[test]
    fn a_documents_actions_keys_and_whens_are_checked_as_the_canvas_checks_them_each_at_its_place_after_the_rest()
     {
        let dir = TestDir::new("document-actions");

        let failure = read_in(
            &dir,
            r#"{"state": {"slide": 0, "mode": "a"}, "items": [
                {"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "mode"}]},
                {"id": "loop", "content": {"kind": "toggle", "value": "mode"}, "do": [{"toggle": "mode"}]},
                {"id": "lone", "content": {"kind": "button", "label": "Lone"}},
                {"id": "words", "content": {"kind": "text", "text": "hi"}, "do": [{"send": "said", "values": ["ghost"]}]}
            ], "keys": {"Right": [{"step": "slide"}], "ArrowLeft": [{"set": {"slide": "one"}}], "Enter": []},
            "when": [{"changes": "nothing", "do": [{"toggle": "slide"}]}]}"#,
        )
        .unwrap_err();
        let unread = read_in(&dir, r#"{"keys": [1], "when": {"changes": "a"}}"#).unwrap_err();
        let read = read_in(
            &dir,
            r#"{"state": {"slide": 0}, "items": [
                {"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "slide", "max": 1}]}
            ], "keys": {"Ctrl+ArrowRight": [{"step": "slide", "max": 1}]},
            "when": [{"changes": "slide", "do": [{"send": "turned", "values": ["slide"]}]}]}"#,
        )
        .unwrap();

        assert_eq!(
            places(&failure),
            [
                ("items[1]", Some("loop"), Code::BadContent),
                ("items[2]", Some("lone"), Code::BadContent),
                ("keys", None, Code::BadDocument),
                ("keys.Enter", None, Code::BadDocument),
                ("items[0].do[0].step", Some("next"), Code::BadDocument),
                ("items[3].do[0].values", Some("words"), Code::NoSuchState),
                ("keys.ArrowLeft[0].set.slide", None, Code::BadDocument),
                ("when[0].changes", None, Code::NoSuchState),
                ("when[0].do[0].toggle", None, Code::BadDocument),
            ]
        );
        assert_eq!(
            places(&unread),
            [
                ("keys", None, Code::BadDocument),
                ("when", None, Code::BadDocument)
            ]
        );
        assert_eq!(read.items[0].actions.len(), 1);
        assert!(read.keys.bound("Ctrl+ArrowRight").is_some());
        assert_eq!(read.when.len(), 1);
    }

    #[test]
    fn a_documents_clocks_are_read_and_checked_as_the_canvas_checks_them_each_at_its_place() {
        let dir = TestDir::new("document-clocks");

        let failure = read_in(
            &dir,
            r#"{"state": {"bpm": 90, "mood": "calm"}, "items": [
                {"id": "go", "content": {"kind": "transport", "clock": "ghost"}},
                {"id": "jump", "content": {"kind": "button", "label": "Jump"}, "do": [{"clock": "song", "seek": 0}]}
            ], "clocks": {
                "song": {"tempo": {"value": "mood"}, "loop": [4, 4], "cues": [
                    {"every": 0.001, "do": [{"send": "beat"}]},
                    {"at": 1, "do": [{"clock": "other", "transport": "play"}]}
                ]},
                "slow": {"tempo": 0}
            }}"#,
        )
        .unwrap_err();
        let unread = read_in(&dir, r#"{"clocks": [1]}"#).unwrap_err();
        let read = read_in(
            &dir,
            r#"{"state": {"bpm": 90}, "items": [
                {"id": "go", "content": {"kind": "transport", "clock": "song", "range": [0, 16]}}
            ], "clocks": {"song": {"tempo": {"value": "bpm"}, "loop": [0, 16],
                "cues": [{"every": 1, "do": [{"send": "beat"}]}]}}}"#,
        )
        .unwrap();

        assert_eq!(
            places(&failure),
            [
                ("clocks.song.loop", None, Code::BadDocument),
                ("clocks.song.cues[0].every", None, Code::BadDocument),
                ("clocks.song.tempo", None, Code::BadDocument),
                ("clocks.slow.tempo", None, Code::BadDocument),
                ("items[0].content.clock", Some("go"), Code::NoSuchClock),
                ("clocks.song.cues[1].do[0].clock", None, Code::NoSuchClock),
            ]
        );
        assert_eq!(places(&unread), [("clocks", None, Code::BadDocument)]);
        assert_eq!(read.clocks.0.len(), 1);
    }

    #[test]
    fn a_documents_tracks_and_transitions_are_read_each_on_its_own_and_checked_at_their_places() {
        let dir = TestDir::new("document-tracks");
        let notes = dir.join("bars.json");
        std::fs::write(
            &notes,
            r#"{"view": [0, 0, 10, 10], "shapes": [{"id": "far", "line": [0, 0, 1, 1]}]}"#,
        )
        .unwrap();
        let board = format!(
            r#"{{"items": [
                {{"id": "bars", "content": {{"kind": "draw", "view": [0, 0, 640, 120], "shapes": [
                    {{"id": "playhead", "group": [{{"line": [0, 0, 0, 120]}}]}}]}}}},
                {{"id": "filed", "content": {{"kind": "draw", "file": {:?}}}}},
                {{"id": "one", "content": {{"kind": "markdown", "markdown": "one"}}}},
                {{"id": "two", "content": {{"kind": "markdown", "markdown": "two"}}}}
            ], "layout": {{"column": [{{"pages": [{{"item": "one"}}, {{"item": "two"}}], "page": "slide", "id": "deck"}},
                {{"item": "bars"}}, {{"item": "filed"}}]}},
            "state": {{"slide": 0}}, "clocks": {{"song": {{"tempo": 120}}}}"#,
            notes.to_str().unwrap()
        );
        let read = read_in(
            &dir,
            &format!(
                r#"{board}, "tracks": [
                    {{"clock": "song", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]], [16, [640, 0]]]}},
                    {{"clock": "song", "item": "filed", "shape": "unknown-here", "property": "opacity", "keys": [[0, 1]]}}
                ], "transitions": [{{"node": "deck", "property": "page", "secs": 0.4}}]}}"#
            ),
        )
        .unwrap();
        let failure = read_in(
            &dir,
            &format!(
                r#"{board}, "tracks": [
                    {{"clock": "beat", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]]]}},
                    {{"clock": "song", "item": "bars", "shape": "dot", "property": "shown", "keys": [[0, true]]}},
                    {{"clock": "song", "item": "bars", "property": "shown", "keys": [[0, true]], "speed": 2}},
                    {{"clock": "song", "node": "deck", "property": "page", "keys": [[1, 0], [0, 1]]}}
                ], "transitions": [{{"node": "deck", "property": "page", "secs": 0}}, 7]}}"#
            ),
        )
        .unwrap_err();
        let unread = read_in(&dir, r#"{"tracks": {"clock": "song"}}"#).unwrap_err();

        assert_eq!(
            read.tracks.len(),
            2,
            "a shape of a drawing from a file is the canvas's to check"
        );
        assert_eq!(read.transitions.len(), 1);
        assert_eq!(
            places(&failure),
            [
                ("tracks[2]", None, Code::BadDocument),
                ("transitions[1]", None, Code::BadDocument),
                ("tracks[0].clock", Some("bars"), Code::NoSuchClock),
                ("tracks[1].shape", Some("bars"), Code::BadDocument),
                ("tracks[3].keys[1]", None, Code::BadDocument),
                ("transitions[0].secs", None, Code::BadDocument),
            ]
        );
        assert_eq!(places(&unread), [("tracks", None, Code::BadDocument)]);
    }

    #[test]
    fn an_items_live_properties_are_read_and_checked_beside_a_file_as_beside_its_own_content_last_of_all()
     {
        let dir = TestDir::new("document-live");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Notes").unwrap();
        let notes = notes.to_str().unwrap();

        let failure = read_in(
            &dir,
            &format!(
                r##"{{"state": {{"count": 0}}, "items": [
                {{"id": "doc", "content": {{"kind": "markdown", "file": "{notes}"}},
                  "live": {{"markdown": {{"format": ["# {{}}", {{"value": "ghost"}}]}}}}}},
                {{"id": "file", "content": {{"kind": "markdown", "file": "{notes}"}}, "live": {{"label": "x"}}}},
                {{"id": "own", "content": {{"kind": "text", "text": "t"}}, "live": {{"text": {{"value": "count"}}}}}},
                {{"id": "go", "content": {{"kind": "button", "label": "Go"}}, "do": [{{"step": "ghost"}}]}}
            ], "layout": {{"column": [{{"item": "own", "live": {{"shown": {{"value": "count"}}}}}}]}}}}"##
            ),
        )
        .unwrap_err();
        let read = read_in(
            &dir,
            &format!(
                r##"{{"state": {{"count": 0}}, "items": [
                {{"id": "doc", "content": {{"kind": "markdown", "file": "{notes}"}},
                  "live": {{"markdown": {{"format": ["# {{}}", {{"value": "count"}}]}}}}}}
            ], "layout": {{"column": [{{"item": "doc", "live": {{"shown": {{"ge": [{{"value": "count"}}, 1]}}}}}}]}}}}"##
            ),
        )
        .unwrap();

        assert_eq!(
            places(&failure),
            [
                ("items[1]", Some("file"), Code::BadContent),
                ("items[3].do[0].step", Some("go"), Code::NoSuchState),
                ("items[0].live.markdown", Some("doc"), Code::NoSuchState),
                ("items[2].live.text", Some("own"), Code::BadDocument),
                ("layout", None, Code::BadDocument),
            ]
        );
        assert!(read.items[0].live.markdown.is_some());
        assert!(read.layout.unwrap().has_shown());
    }

    #[test]
    fn a_documents_expressions_keep_to_their_cap_together_told_last_at_the_one_that_passes_it_as_the_canvas_does()
     {
        // As the canvas's test of `keep_document` has them (crates/app/src/items.rs): 16 texts, each with a `shown` of
        // 256 nodes, 4,096 together, the cap; one node more, a 17th item with a `shown` of 1; then a 17th item whose
        // title of 2 nodes takes them past it, and whose caption names a value the state lacks.
        let shown = serde_json::json!({"and": vec![serde_json::json!({"value": "on"}); 255]});
        let mut items: Vec<serde_json::Value> = (0..16)
            .map(|number| {
                serde_json::json!({
                    "id": format!("t{number}"), "content": {"kind": "text", "text": "t"}, "live": {"shown": shown}
                })
            })
            .collect();
        let full = serde_json::json!({"state": {"on": true}, "items": items});
        let read = read_text(&full.to_string(), &env()).unwrap();
        assert_eq!(read.items.len(), 16, "at the cap");

        let mut one_more = items.clone();
        one_more.push(serde_json::json!({
            "id": "more", "content": {"kind": "text", "text": "m"}, "live": {"shown": {"value": "on"}}
        }));
        let failure = read_text(
            &serde_json::json!({"state": {"on": true}, "items": one_more}).to_string(),
            &env(),
        )
        .unwrap_err();
        assert_eq!(
            places(&failure),
            [("items[16].live.shown", Some("more"), Code::TooLarge)]
        );
        assert_eq!(
            failure.problems[0].message,
            "the board's expressions hold 4097 nodes together, past the 4096 a board's expressions hold, and this \
             one, of 1, takes them past it"
        );

        items.push(serde_json::json!({
            "id": "past", "content": {"kind": "text", "text": "p"},
            "live": {"title": {"format": ["{}", {"value": "on"}]}, "caption": {"value": "gone"}}
        }));
        let past = serde_json::json!({"state": {"on": true}, "items": items});
        let failure = read_text(&past.to_string(), &env()).unwrap_err();

        assert_eq!(
            places(&failure),
            [
                ("items[16].live.caption", Some("past"), Code::NoSuchState),
                ("items[16].live.title", Some("past"), Code::TooLarge),
            ]
        );
        assert_eq!(
            failure.problems[1].message,
            "the board's expressions hold 4099 nodes together, past the 4096 a board's expressions hold, and this \
             one, of 2, takes them past it"
        );
    }

    #[test]
    fn a_documents_marks_keep_to_their_cap_together_told_after_its_items_problems_and_before_its_expressions()
     {
        // As the canvas's test of `keep_document` has them (crates/app/src/items.rs): ten images of 100 marks, 1,000
        // together, the cap; then the board's expressions at their cap, a text with marks, a problem of its own, and
        // an image with one mark more than the board's cap and one node more than its expressions'.
        let rings =
            |count: usize| serde_json::json!(vec![serde_json::json!({"at": [1, 1]}); count]);
        let image = |id: &str, marks: usize| {
            serde_json::json!({
                "id": id, "marks": rings(marks),
                "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}
            })
        };
        let mut items: Vec<serde_json::Value> = (0..10)
            .map(|number| image(&format!("p{number}"), 100))
            .collect();
        let full = serde_json::json!({"state": {"on": true}, "items": items});
        let read = read_text(&full.to_string(), &env()).unwrap();
        assert_eq!(read.items.len(), 10, "at the cap");

        let shown = serde_json::json!({"and": vec![serde_json::json!({"value": "on"}); 255]});
        items.extend((0..16).map(|number| {
            serde_json::json!({
                "id": format!("t{number}"), "content": {"kind": "text", "text": "t"}, "live": {"shown": shown}
            })
        }));
        items.push(serde_json::json!({
            "id": "note", "marks": rings(1), "content": {"kind": "text", "text": "n"}
        }));
        let mut more = image("more", 1);
        more["live"] = serde_json::json!({"shown": {"value": "on"}});
        items.push(more);
        let past = serde_json::json!({"state": {"on": true}, "items": items});
        let failure = read_text(&past.to_string(), &env()).unwrap_err();

        assert_eq!(
            places(&failure),
            [
                ("items[26]", Some("note"), Code::BadContent),
                ("items[27].marks", Some("more"), Code::TooLarge),
                ("items[27].live.shown", Some("more"), Code::TooLarge),
            ]
        );
        assert_eq!(
            failure.problems[1].message,
            "the board's images hold 1001 marks together, past the 1000 a board's images hold, and this item, with \
             1, takes them past it"
        );
    }

    #[test]
    fn a_documents_scenes_keep_to_a_boards_cap_told_at_the_scene_that_passes_it() {
        // As the canvas's `keep_document` has them: 16 scenes and a text read; a 17th scene is too many, told at its
        // own place and not at the text between.
        let scene = |id: &str| {
            serde_json::json!({
                "id": id, "content": {"kind": "scene", "nodes": [{"box": [1, 1, 1]}]}
            })
        };
        let mut items: Vec<serde_json::Value> =
            (0..16).map(|number| scene(&format!("s{number}"))).collect();
        items.push(serde_json::json!({"id": "note", "content": {"kind": "text", "text": "n"}}));
        let full = serde_json::json!({"items": items});
        let read = read_text(&full.to_string(), &env()).unwrap();
        assert_eq!(read.items.len(), 17, "at the cap");

        items.push(scene("more"));
        let past = serde_json::json!({"items": items});
        let failure = read_text(&past.to_string(), &env()).unwrap_err();
        assert_eq!(
            places(&failure),
            [("items[17]", Some("more"), Code::TooLarge)]
        );
        assert_eq!(
            failure.problems[0].message,
            symbios_canvas_protocol::board_scenes_failure().message
        );
    }

    #[test]
    fn a_documents_scene_is_refused_for_its_words_and_its_nodes_before_a_model_file_is_read() {
        // A missing model file and a fault the canvas finds first, the title's or the scene's: the canvas's fault
        // (`keep_reading` checks the words, then the scene, before it reads a model), not the file's.
        let gone = "/nowhere/at/all/gone.glb";
        let long = "t".repeat(symbios_canvas_protocol::MAX_LABEL_BYTES + 1);
        for (item, code, says) in [
            (
                serde_json::json!({"id": "s", "title": long,
                                   "content": {"kind": "scene", "nodes": [{"file": gone}]}}),
                Code::TooLarge,
                "the title holds 4097 bytes",
            ),
            (
                serde_json::json!({"id": "s", "content": {"kind": "scene",
                                   "nodes": [{"file": gone}, {"box": [1, 1, 1], "move": [0, 2e6, 0]}]}}),
                Code::BadContent,
                "`content.nodes[1].move` holds 2000000",
            ),
            (
                serde_json::json!({"id": "s", "content": {"kind": "scene",
                                   "nodes": vec![serde_json::json!({"file": gone}); 1001]}}),
                Code::TooLarge,
                "the scene holds 1001 nodes",
            ),
        ] {
            let document = serde_json::json!({"items": [item]});
            let failure = read_text(&document.to_string(), &env()).unwrap_err();
            assert_eq!(places(&failure), [("items[0]", Some("s"), code)], "{says}");
            assert!(
                failure.problems[0].message.contains(says),
                "{says}: {:?}",
                failure.problems[0]
            );
        }
        // With no other fault, the file is told.
        let document = serde_json::json!({"items": [
            {"id": "s", "content": {"kind": "scene", "nodes": [{"file": gone}]}}
        ]});
        let failure = read_text(&document.to_string(), &env()).unwrap_err();
        assert_eq!(places(&failure), [("items[0]", Some("s"), Code::Io)]);
    }

    #[test]
    fn a_documents_keys_are_told_after_its_controls_values_in_the_canvass_order() {
        let dir = TestDir::new("document-doing-order");

        let failure = read_in(
            &dir,
            r#"{"state": {}, "items": [
                {"id": "gain", "content": {"kind": "slider", "value": "gain", "min": 0, "max": 1}}
            ], "keys": {"Foo": [{"send": "foo"}]}}"#,
        )
        .unwrap_err();

        // As the canvas's `keep_document` tells them (crates/app/src/items.rs): the values the controls show, then the
        // keys and whens with their own rules, so that "the first" is the same problem from both.
        assert_eq!(
            places(&failure),
            [
                ("items[0].content.value", Some("gain"), Code::NoSuchState),
                ("keys", None, Code::BadDocument),
            ]
        );
    }

    #[test]
    fn an_item_with_a_fault_in_its_content_and_one_in_its_do_is_refused_for_its_content_as_the_canvas_does()
     {
        let dir = TestDir::new("document-content-before-do");
        let slider = serde_json::json!({"kind": "slider", "value": "gain", "min": 5, "max": 1});
        let control: symbios_canvas_protocol::Control =
            serde_json::from_value(slider.clone()).unwrap();
        let document = serde_json::json!({"state": {"gain": 0}, "items": [
            {"id": "gain", "content": slider, "do": [{"send": "moved"}]}
        ]});

        let failure = read_in(&dir, &document.to_string()).unwrap_err();

        // The canvas's `keep_reading` checks the content, then the `do` (crates/app/src/items.rs).
        let expected = control.check().unwrap_err();
        assert_eq!(
            places(&failure),
            [("items[0]", Some("gain"), expected.code)]
        );
        assert_eq!(failure.problems[0].message, expected.message);
    }

    /// The patch `json`, in a file of its own in `dir`, read.
    fn patch_in(dir: &TestDir, json: &str) -> Result<Patch, Failure> {
        let path = dir.join("patch.json");
        std::fs::write(&path, json).unwrap();
        read_patch(Some(path.to_str().unwrap()), &env())
    }

    /// A layout of one column of `leaves` items, each named by 64 digits, written without spaces, with each item's
    /// weight written as `weight` when one is given.
    fn column(leaves: usize, weight: Option<&str>) -> String {
        let leaf = |n: usize| match weight {
            Some(weight) => format!(r#"{{"item":"{n:064}","weight":{weight}}}"#),
            None => format!(r#"{{"item":"{n:064}"}}"#),
        };
        format!(
            r#"{{"column":[{}]}}"#,
            (0..leaves).map(leaf).collect::<Vec<_>>().join(",")
        )
    }

    #[test]
    fn a_layout_counts_as_it_travels_and_not_as_the_document_writes_it() {
        let dir = TestDir::new("layout-travels");
        let cap = symbios_canvas_protocol::MAX_SMALL_LINE_BYTES;
        // Spaces do not travel.
        let padded = format!(r#"{{"column": [{}{{"item": "a"}}]}}"#, " ".repeat(cap));
        let document = read_in(
            &dir,
            &format!(
                r#"{{"items": [{{"id": "a", "content": {{"kind": "text", "text": "x"}}}}], "layout": {padded}}}"#
            ),
        );
        let patch = patch_in(
            &dir,
            &format!(r#"[{{"layout": {padded}}}, {{"layout": {padded}}}]"#),
        );
        // A weight written `1e15` travels as `1000000000000000.0`: these layouts are within the cap together as the
        // file writes them, and past it as they travel.
        let weighted = column(3_500, Some("1e15"));
        let travels =
            travelling_len(Some(&serde_json::from_str::<Node>(&weighted).unwrap())).unwrap();
        let count = cap / travels + 1;
        assert!(
            count * weighted.len() <= cap && count * travels > cap,
            "{} bytes written and {travels} travelling",
            weighted.len()
        );
        let changes = vec![format!(r#"{{"layout": {weighted}}}"#); count].join(", ");
        let past = patch_in(&dir, &format!("[{changes}]")).unwrap_err();

        assert!(document.is_ok(), "{document:?}");
        assert!(patch.is_ok(), "{patch:?}");
        let last = format!("changes[{}]", count - 1);
        assert_eq!(places(&past), [(last.as_str(), None, Code::TooLarge)]);
    }

    fn places(failure: &Failure) -> Vec<(&str, Option<&str>, Code)> {
        failure
            .problems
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
    fn a_patch_reads_as_its_list_or_as_its_request_with_its_files_named_by_their_hashes_each_once()
    {
        let dir = TestDir::new("patch-read");
        let figure = dir.join("figure.png");
        std::fs::write(&figure, png()).unwrap();
        let list = format!(
            r#"[
                {{"put": {{"id": "fig", "caption": "the figure", "content": {{"kind": "image", "file": "{figure}", "alt": "red"}}}}}},
                {{"put": {{"id": "again", "content": {{"kind": "image", "file": "{figure}"}}}}}},
                {{"put": {{"id": "note", "content": {{"kind": "text", "text": "hi"}}}}}},
                {{"remove": "old"}},
                {{"set": {{"item": "fig", "title": null, "caption": "now"}}}},
                {{"layout": {{"row": [{{"item": "fig"}}, {{"item": "note"}}]}}}},
                {{"layout": null}},
                {{"title": "Review"}}
            ]"#,
            figure = figure.display(),
        );

        let patch = patch_in(&dir, &list).unwrap();
        let request = patch_in(&dir, &format!(r#"{{"changes": {list}}}"#)).unwrap();

        assert_eq!(patch, request, "both shapes read alike");
        let id = |name: &str| Id::new(name).unwrap();
        let png_hash = ContentHash::of(&png());
        assert_eq!(
            patch.changes[0],
            Change::Put(Item {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("fig"),
                title: None,
                caption: Some("the figure".into()),
                content: Content::Stored {
                    kind: Kind::Image,
                    hash: png_hash.clone(),
                    alt: Some("red".into()),
                },
            })
        );
        assert_eq!(patch.changes[3], Change::Remove(id("old")));
        assert_eq!(
            patch.changes[4],
            Change::Set(ItemSet {
                item: id("fig"),
                title: Some(None),
                caption: Some(Some("now".into())),
                alt: None,
                mark: None,
                marks: None,
            })
        );
        assert_eq!(patch.changes[6], Change::Layout(None));
        assert_eq!(patch.changes[7], Change::Title("Review".into()));
        let files: Vec<(&str, &str)> = patch
            .files
            .iter()
            .map(|file| (file.at.as_str(), file.item.as_str()))
            .collect();
        assert_eq!(files, [("changes[0]", "fig")], "each file once");
        assert_eq!(patch.files[0].hash, png_hash);
    }

    #[test]
    fn every_problem_of_a_patch_is_found_each_at_its_change() {
        let dir = TestDir::new("patch-problems");
        let long = "x".repeat(symbios_canvas_protocol::MAX_LABEL_BYTES + 1);
        let json = format!(
            r#"[
                {{"put": {{"id": "gone", "content": {{"kind": "image", "file": "{gone}"}}}}}},
                {{"put": {{"id": "rows", "content": {{"kind": "table", "columns": ["a", "b"], "rows": [[1]]}}}}}},
                {{"remove": "a b"}},
                {{"set": {{"item": "fig"}}}},
                {{"set": {{"item": "fig", "caption": "{long}"}}}},
                {{"set": {{"item": "fig", "colour": "red"}}}},
                {{"layout": {{"row": []}}}},
                {{"layout": {{"rows": []}}}},
                {{"title": "{long}"}},
                {{"move": "fig"}},
                {{"remove": "a", "title": "b"}},
                {{}},
                "remove",
                {{"remove": "fine"}}
            ]"#,
            gone = dir.join("gone.png").display(),
        );

        let failure = patch_in(&dir, &json).unwrap_err();

        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure.message.starts_with("the patch has 13 problems"),
            "{}",
            failure.message
        );
        assert_eq!(
            places(&failure),
            [
                ("changes[0]", Some("gone"), Code::Io),
                ("changes[1]", Some("rows"), Code::BadContent),
                ("changes[2]", None, Code::BadDocument),
                ("changes[3]", Some("fig"), Code::BadDocument),
                ("changes[4]", Some("fig"), Code::TooLarge),
                ("changes[5]", Some("fig"), Code::BadDocument),
                ("changes[6]", None, Code::BadLayout),
                ("changes[7]", None, Code::BadLayout),
                ("changes[8]", None, Code::TooLarge),
                ("changes[9]", None, Code::BadDocument),
                ("changes[10]", None, Code::BadDocument),
                ("changes[11]", None, Code::BadDocument),
                ("changes[12]", None, Code::BadDocument),
            ]
        );
        assert!(
            failure.problems[5].message.contains("colour"),
            "{}",
            failure.problems[5].message
        );
        assert_eq!(
            failure.problems[10].message,
            "a change is an object of one key, one of put, remove, set, layout, title, state, and this one has `remove` \
             and `title`"
        );
        assert!(
            failure.problems[11].message.ends_with("this one has none"),
            "{}",
            failure.problems[11].message
        );
    }

    #[test]
    fn a_patchs_state_change_reads_as_the_canvas_reads_it_and_names_a_value() {
        let dir = TestDir::new("patch-state");

        let patch = patch_in(&dir, r#"[{"state": {"bpm": 120, "swing": null}}]"#).unwrap();
        let failure = patch_in(
            &dir,
            &format!(
                r#"[{{"state": {{}}}}, {{"state": {{"bpm": 90, "bpm": 120}}}}, {{"state": {{"bpm": [90]}}}},
                    {{"state": {{"key": "{}"}}}}, {{"state": {{"a b": 1}}}}]"#,
                "w".repeat(symbios_canvas_protocol::MAX_STATE_TEXT_BYTES + 1)
            ),
        )
        .unwrap_err();

        let id = |name: &str| Id::new(name).unwrap();
        assert_eq!(
            patch.changes,
            [Change::State(BTreeMap::from([
                (id("bpm"), Some(StateValue::Number(120.0))),
                (id("swing"), None),
            ]))]
        );
        assert_eq!(
            places(&failure),
            [
                ("changes[0]", None, Code::BadDocument),
                ("changes[1]", None, Code::BadDocument),
                ("changes[2]", None, Code::BadDocument),
                ("changes[3]", None, Code::TooLarge),
                ("changes[4]", None, Code::BadDocument),
            ]
        );
        assert!(
            failure.problems[1]
                .message
                .contains("the name `bpm` is given twice"),
            "{}",
            failure.problems[1].message
        );
    }

    #[test]
    fn a_patch_past_its_changes_is_one_problem_and_its_layouts_and_tables_share_their_caps() {
        let dir = TestDir::new("patch-caps");
        let removes = |count: usize| vec![r#"{"remove": "a"}"#; count].join(",");
        // 304,012 bytes as it travels: three fit in a patch's layouts, and a fourth does not.
        let wide = format!(r#"{{"layout": {}}}"#, column(4_000, None));
        let quarter = symbios_canvas_protocol::MAX_TABLE_CELLS / 4;
        let table = |id: &str, rows: usize| {
            format!(
                r#"{{"put": {{"id": "{id}", "content": {{"kind": "table", "columns": ["n"], "rows": [{}]}}}}}}"#,
                vec!["[0]"; rows].join(",")
            )
        };

        let most = patch_in(&dir, &format!("[{}]", removes(MAX_PATCH_CHANGES)));
        let too_many =
            patch_in(&dir, &format!("[{}]", removes(MAX_PATCH_CHANGES + 1))).unwrap_err();
        let layouts = patch_in(&dir, &format!("[{}]", [wide.as_str(); 3].join(", ")));
        let past_layouts = patch_in(
            &dir,
            &format!(
                r#"[{}, {{"title": "fine"}}]"#,
                [wide.as_str(); 4].join(", ")
            ),
        )
        .unwrap_err();
        let tables = patch_in(
            &dir,
            &format!(
                "[{}, {}, {}]",
                table("a", quarter),
                table("b", quarter),
                table("c", 1)
            ),
        )
        .unwrap_err();
        let unread = patch_in(&dir, "[\n{\"remove\": \"a\"},\n]").unwrap_err();
        let not_a_patch = patch_in(&dir, r#"{"changes": [], "board": "x"}"#).unwrap_err();

        assert!(most.is_ok(), "{most:?}");
        assert_eq!(places(&too_many), [("changes", None, Code::TooLarge)]);
        assert!(layouts.is_ok(), "{layouts:?}");
        assert_eq!(
            places(&past_layouts),
            [("changes[3]", None, Code::TooLarge)]
        );
        assert_eq!(places(&tables), [("changes[2]", Some("c"), Code::TooLarge)]);
        assert!(
            unread.message.starts_with("the patch has a problem"),
            "{}",
            unread.message
        );
        assert_eq!(unread.problems[0].at, "line 3, column 1");
        assert!(
            unread.problems[0]
                .message
                .starts_with("the patch does not read"),
            "{}",
            unread.problems[0].message
        );
        assert!(
            not_a_patch.problems[0].message.contains("board"),
            "{}",
            not_a_patch.problems[0].message
        );
    }

    /// A hash as the canvas answers one.
    const HASH: &str = "4a7d1ed414474e40c3b2a19f0e5d6c7b";

    #[test]
    fn a_board_as_board_get_answers_it_is_written_as_a_document_that_reads_back_as_it_was_put() {
        use serde_json::json;
        let got = json!({
            "board": "plan", "session": "s1", "title": "The plan", "revision": 6,
            "layout": {"column": [{"item": "intro"}, {"row": [{"item": "fig"}, {"item": "tempo"}]}]},
            "items": [
                {"id": "intro", "title": "Two ways to go",
                 "content": {"kind": "markdown", "hash": HASH, "size": 36}},
                {"id": "fig", "caption": "0.26.1", "content": {"kind": "image", "hash": HASH, "format": "png",
                 "size": 48213, "width": 1280, "height": 800, "alt": "the old hair"}},
                {"id": "tempo", "content": {"kind": "slider", "value": "bpm", "min": 40, "max": 200,
                 "label": "Tempo"}},
                {"id": "beep", "content": {"kind": "sound", "tone": {"shape": "click"}, "secs": 0.05,
                 "label": "Tick"}},
                {"id": "talk", "content": {"kind": "feed", "chat": true, "entries": 2}}
            ],
            "state": {"bpm": 90},
            "keys": {"ArrowRight": [{"send": "next"}]},
            "when": [{"changes": "bpm", "do": [{"send": "tempo", "values": ["bpm"]}]}],
            "sound": {"allowed": false, "sounding": []}
        });
        let layout = got["layout"].clone();
        let written = of_board(board_of(got).unwrap()).unwrap();
        // It is written in the order a document is: its title first, then its items, each with its id first.
        let line = serde_json::to_string(&written).unwrap();
        assert!(
            line.starts_with(
                r#"{"title":"The plan","items":[{"id":"intro","title":"Two ways to go","content":"#
            ),
            "{line}"
        );
        let document = serde_json::to_value(&written).unwrap();

        for gone in ["board", "session", "revision", "sound"] {
            assert!(document.get(gone).is_none(), "{gone}: {document}");
        }
        assert_eq!(
            document["items"][0],
            json!({"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "hash": HASH}})
        );
        assert_eq!(
            document["items"][1]["content"],
            json!({"kind": "image", "hash": HASH, "alt": "the old hair"})
        );
        assert_eq!(
            document["items"][4]["content"],
            json!({"kind": "feed", "chat": true})
        );
        assert_eq!(document["layout"], layout);
        let read = read_text(&document.to_string(), &env()).unwrap();
        assert_eq!(read.title.as_deref(), Some("The plan"));
        assert!(read.files.is_empty(), "a content by its hash names no file");
        assert_eq!(
            serde_json::to_value(&read.items).unwrap(),
            document["items"],
            "each item reads back as it is written"
        );
        assert_eq!(
            (
                serde_json::to_value(&read.state).unwrap(),
                serde_json::to_value(&read.keys).unwrap(),
                read.when.len()
            ),
            (
                json!({"bpm": 90}),
                json!({"ArrowRight": [{"send": "next"}]}),
                1
            )
        );
        // A board of no items, layout or state is a title alone.
        let bare = json!({"board": "b", "session": "s1", "title": "b", "revision": 1, "layout": null, "items": []});
        assert_eq!(
            serde_json::to_value(of_board(board_of(bare).unwrap()).unwrap()).unwrap(),
            json!({"title": "b", "items": []})
        );
    }

    /// The names of the fields [`Board`] reads, as its `Deserialize` names them to a deserializer.
    fn board_fields() -> &'static [&'static str] {
        /// A failure that carries the fields a struct named.
        #[derive(Debug)]
        struct Named(&'static [&'static str]);

        impl fmt::Display for Named {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{:?}", self.0)
            }
        }

        impl std::error::Error for Named {}

        impl serde::de::Error for Named {
            fn custom<T: fmt::Display>(_: T) -> Self {
                Self(&[])
            }
        }

        /// A deserializer that reads nothing, and fails with the fields a struct names to it.
        struct Asked;

        impl<'de> Deserializer<'de> for Asked {
            type Error = Named;

            fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Named> {
                Err(Named(&[]))
            }

            fn deserialize_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Named> {
                Err(Named(fields))
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
                unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
            }
        }

        Board::deserialize(Asked).unwrap_err().0
    }

    #[test]
    fn a_board_with_a_field_this_command_line_does_not_know_is_refused_rather_than_written_without_it()
     {
        use serde_json::json;
        // The fields it knows are the board's own, all of them, so that one added to the board is known here too.
        assert_eq!(board_fields(), BOARD_FIELDS);

        let board = json!({"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "layout": null,
                           "items": [], "sound": {"allowed": false, "sounding": []}});
        assert!(board_of(board.clone()).is_ok());
        let mut newer = board;
        newer["frames"] = json!({"each": 2});
        let failure = board_of(newer).unwrap_err();
        assert_eq!(failure.code, Code::Internal, "{failure:?}");
        assert!(failure.message.contains("`frames`"), "{}", failure.message);
        assert!(failure.hint.contains("newer build"), "{}", failure.hint);
    }

    #[test]
    fn what_board_get_prints_given_as_a_document_is_told_to_take_the_board_as_a_document() {
        use serde_json::json;
        let hints = |document: serde_json::Value| {
            let failure = read_text(&document.to_string(), &env()).unwrap_err();
            assert_eq!(failure.code, Code::BadDocument, "{failure:?}");
            failure
                .problems
                .into_iter()
                .map(|problem| (problem.at, problem.hint))
                .collect::<Vec<_>>()
        };
        let result = json!({"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "layout": null,
                            "items": []});
        // A document that does not read has one problem, at its line and column.
        let told = |document: serde_json::Value| {
            let hints = hints(document);
            assert_eq!(hints.len(), 1, "{hints:?}");
            assert!(hints[0].0.starts_with("line 1, column "), "{hints:?}");
            hints[0].1.clone()
        };
        assert_eq!(told(result.clone()), GOT_HINT, "its result");
        assert_eq!(
            told(json!({"ok": true, "result": result})),
            GOT_HINT,
            "its whole line"
        );
        // What `board get --document` prints, whole, is told to take its result alone.
        let document = json!({"title": "The plan", "items": []});
        assert!(read_text(&document.to_string(), &env()).is_ok());
        assert_eq!(
            told(json!({"ok": true, "result": document})),
            ANSWER_HINT,
            "the whole line of --document"
        );
        assert_eq!(
            told(json!({"title": "x", "colour": "red"})),
            UNREAD_HINT,
            "any other document that does not read"
        );

        // Its items in a document of their own: each content as `board get` describes it is told so, by a field that
        // only `board get` gives, and one that is wrong otherwise is not: a drawing's size, of two numbers or of one,
        // and its view and shapes, are its own fields where it gives no hash.
        let items = json!({"items": [
            {"id": "a", "content": {"kind": "markdown", "hash": HASH, "size": 36}},
            {"id": "b", "content": {"kind": "image", "hash": HASH, "format": "png", "size": 9, "width": 1,
             "height": 1}},
            {"id": "c", "content": {"kind": "sound", "tone": {"shape": "click"}, "secs": 0.05}},
            {"id": "d", "content": {"kind": "scene", "nodes": [{"box": [1, 1, 1]}], "models": {}}},
            {"id": "e", "content": {"kind": "feed", "entries": 2}},
            {"id": "f", "content": {"kind": "code", "hash": HASH, "lines": 3}},
            {"id": "g", "content": {"kind": "table", "hash": HASH, "rows": 2}},
            {"id": "h", "content": {"kind": "markdown", "markdown": "x", "colour": "red"}},
            {"id": "i", "content": {"kind": "draw", "view": [0, 0, 1, 1], "size": [2, 2], "shapes": [],
             "colour": 1}},
            {"id": "j", "content": {"kind": "draw", "view": [0, 0, 1, 1], "size": 400, "shapes": []}}
        ]});
        let told = hints(items);
        let expected: Vec<(String, String)> = [
            ("items[0]", Some("size")),
            ("items[1]", Some("format")),
            ("items[2]", Some("secs")),
            ("items[3]", Some("models")),
            ("items[4]", Some("entries")),
            ("items[5]", Some("lines")),
            ("items[6]", Some("rows")),
            ("items[7]", None),
        ]
        .into_iter()
        .map(|(at, field)| {
            (
                at.to_owned(),
                field.map_or_else(|| UNREAD_HINT.to_owned(), described_hint),
            )
        })
        // What a document looks like is said once, at the first item it is said of (canvas #87).
        .chain(
            ["items[8]", "items[9]"]
                .map(|at| (at.to_owned(), "the same as at `items[7]`".to_owned())),
        )
        .collect();
        assert_eq!(told, expected);
    }
}
