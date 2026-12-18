//! What `canvas item put` and `canvas content put` send: a content, read from a file or stdin, as its kind takes it,
//! or for an item one the canvas's store holds, named by its hash; what `canvas kinds` prints, the canvas's
//! description with how the command line reads each kind; and what `canvas layout set` sends: a board's layout, read
//! the same way.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize as _};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use symbios_canvas_protocol::describe::FieldInfo;
use symbios_canvas_protocol::draw::MAX_GROUP_DEPTH;
use symbios_canvas_protocol::{
    Bytes, Cell, Code, Content, ContentHash, Control, Failure, ImageFormat, Kind,
    MAX_CONTENT_BYTES, MAX_PARTED_BYTES, MAX_SMALL_LINE_BYTES, ModelFile, Node, Scene, Sound,
    SoundSource, StoredTable, check_model_size, describe, no_files, read_code, read_draw,
    read_model, read_sound, read_styled,
};

use crate::Env;
use crate::known::{self, Described};

/// What `canvas item put` reads each kind from, and the options it takes for it besides `--title` and `--caption`, in
/// the order of [`Content::KINDS`], but the controls and the feed, which no file holds ([`CONTROL_FROM`],
/// [`FEED_FROM`]). `canvas content put` reads a kind from the same, but a scene, which the store keeps none of, and
/// `--hash` names one the canvas's store holds in place of any kind that has the field ([`NAMED`]). The rest of what
/// `canvas kinds` says comes from the protocol crate.
const KINDS: [(&str, &str, &[&str]); 9] = [
    ("text", "a UTF-8 text file, or stdin", &[]),
    ("markdown", "a UTF-8 Markdown file, or stdin", &[]),
    ("image", "a PNG or JPEG file, or stdin", &["--alt"]),
    (
        "table",
        "CSV with a header row, or the JSON object {\"columns\": [...], \"rows\": [[...], ...]}, as a file or stdin",
        &[],
    ),
    (
        "styled",
        "the JSON object {\"spans\": [...]}, as a file or stdin",
        &[],
    ),
    (
        "code",
        "the JSON object {\"lines\": [...], \"first\": ..., \"diff\": ..., \"marks\": [...]}, of which only `lines` \
         is needed, as a file or stdin",
        &[],
    ),
    (
        "draw",
        "the JSON object {\"view\": [...], \"size\": [...], \"shapes\": [...]}, of which `size` may be left out, as \
         a file or stdin",
        &[],
    ),
    (
        "sound",
        "a WAV file (PCM of 8 to 32 bits, or float) or an OGG Vorbis file, or stdin, which `canvas item put` keeps \
         in the canvas's store first and then names by its hash; a tone needs no file: give its `tone` in an \
         item's content, in a document or a patch",
        &[],
    ),
    ("scene", SCENE_FROM, &[]),
];

/// The word `canvas content put --kind` takes for a model of a scene, a GLB or a glTF, which is no item's kind: a
/// scene's node shows it.
pub const MODEL: &str = "model";

/// What the command line reads a file beside a glTF as, for its put: its own bytes, which the model's check read
/// ([`load_model`]). No word `canvas content put --kind` takes: such a file is put with its model.
pub const BESIDE: &str = "a model's file";

/// What `canvas kinds` gives as the `from` of a control, which has no `options`: no file holds one, and only a
/// document or a patch puts one.
const CONTROL_FROM: &str = "its fields, in an item's content, in a document (`canvas board apply`) or a patch's `put` \
                            (`canvas board patch`): no file holds a control, and `canvas item put` puts none";

/// What `canvas kinds` gives as the `from` of a feed, which has no `options`: it holds no content, and only a
/// document or a patch puts one, or `canvas chat`, which writes a board of one.
const FEED_FROM: &str = "its fields, in an item's content, in a document (`canvas board apply`) or a patch's `put` \
                         (`canvas board patch`), or `canvas chat`, which writes a board of one feed: a feed holds no \
                         content, so no file holds one, and `canvas item put` puts none";

/// What `canvas item put` reads a scene from (canvas #22): its fields as JSON, each node's model a file the command
/// line keeps in the store first, or its hash. A scene is held as it is put, so the store keeps none to name.
const SCENE_FROM: &str = "the JSON object {\"nodes\": [...], \"camera\": ..., \"size\": ..., \"background\": ...}, of \
                          which only `nodes` is needed, as a file or stdin, each node's model given as `file`, the \
                          path of a GLB or a glTF, which the command line checks as the canvas checks a model and \
                          keeps in the canvas's store first, with the files beside a glTF in its folder that it \
                          names, or as `model`, the hash `canvas content put \
                          --kind model` answered; the same in an item's content in a document or a patch. A scene \
                          is held as it is put, so the store keeps none to name by its hash; `canvas show chair.glb` \
                          shows a model alone";

/// What `canvas kinds` adds to the `from` of each kind that has the field `hash`: the content can be one the store
/// holds.
const NAMED: &str = "; or, with --hash, a content of the kind that the canvas's store holds, as `canvas content put` \
                     keeps it from the same";

/// `canvas kinds`: what the canvas knows, as `described` gives it: the running canvas's description, or, when none
/// describes itself, that of the canvas that came with this command line, with a note that says why. A description
/// holds the requests the canvas answers, the fields of an item, every kind an item can be with what it shows, its
/// fields and their types, its limits and the first build that has it, the fields of a layout's node, the fields of
/// a `board_apply`, the changes of a `board_patch`, the types of a value of a board's state, and the canvas's
/// limits. The command line adds to each kind what `canvas item put` reads it from and the options it
/// takes, joined by the kind's name, so that a kind it has no reading of, as a newer canvas's may be, comes without
/// them; and to the running canvas's description, what only the command line knows ([`known::known_only_here`]).
///
/// What it prints is what `asked` asks for (canvas #76): an index of the kinds, a line each with what each shows, and
/// the names of the other parts; one kind, or one part, by its name; or everything. A name that is neither is refused,
/// with where to find the names.
pub fn kinds(described: &Described, asked: Asked<'_>) -> Result<Value, Failure> {
    let own = "this is what the canvas that came with this command line knows";
    let (description, note) = match described {
        Described::Canvas(canvas) => ((**canvas).clone(), None),
        Described::NoCanvas => (
            describe::description(),
            Some(format!("no canvas runs: {own}; `canvas start` starts it")),
        ),
        Described::Older => (
            describe::description(),
            Some(format!(
                "the running canvas does not answer `describe`: it is of a build from before it, older than this \
                 command line, and may lack some of what this lists. {}",
                known::restart_hint()
            )),
        ),
        Described::Failed(failure) => (
            describe::description(),
            Some(format!(
                "the canvas's description could not be had: {}; {own}",
                failure.message
            )),
        ),
    };
    // The live properties every kind has, said once, under `live`, beside each kind's own (canvas #76).
    let every: Vec<&FieldInfo> = match description.kinds.split_first() {
        Some((first, rest)) => first
            .live
            .iter()
            .filter(|property| rest.iter().all(|info| info.live.contains(property)))
            .collect(),
        None => Vec::new(),
    };
    let kinds: Vec<Value> = description
        .kinds
        .iter()
        .map(|info| {
            let own = KINDS.iter().find(|(kind, ..)| *kind == info.kind);
            let mut described = json!(info);
            described["live"] = info
                .live
                .iter()
                .filter(|property| !every.contains(property))
                .map(|property| json!(property))
                .collect();
            if let Some((_, from, own)) = own {
                let options: Vec<&str> = ["--title", "--caption"]
                    .into_iter()
                    .chain(own.iter().copied())
                    .collect();
                // A canvas from before content by hash has no `hash` to name one by.
                let named = if info.fields.iter().any(|field| field.name == "hash") {
                    NAMED
                } else {
                    ""
                };
                described["from"] = json!(format!("{from}{named}"));
                described["options"] = json!(options);
            } else if Control::KINDS.contains(&info.kind.as_str()) {
                described["from"] = json!(CONTROL_FROM);
            } else if info.kind == "feed" {
                described["from"] = json!(FEED_FROM);
            }
            described
        })
        .collect();
    let mut printed = json!({
        "described_by": if note.is_none() { "canvas" } else { "command line" },
        "build": description.build,
        "command_line_build": describe::BUILD,
        "protocol": description.protocol,
        "about": "what the canvas knows: the running one's, as it describes itself, or the one's that came with this \
                  command line when none does, as `described_by` says, with a `note` that says why. `requests` are \
                  the requests it answers; `item` and each kind's `fields` are the JSON of an `item_put` call, \
                  `layout` the keys of a layout's node, `apply` the fields of a `board_apply` beside its board, \
                  `changes` the changes of a `board_patch`, `values` the types of a value of a board's state, `event` \
                  the fields every event has, and `events` the kinds of event it sends, each with its payload's \
                  fields, which `canvas events` prints; `actions` the keys of an action a board runs by itself, \
                  `triggers` what runs actions, an item's `do` and a document's `keys` and `when`, `key_names` \
                  the keys a document's `keys` may bind, and `operators` the operators of an expression, which an \
                  item's `live` and the live properties are worked out by, `live` those every kind has, said once, \
                  beside each kind's own in its `live`; since 0.1.0, `tracks` the \
                  fields of a document's track, `transitions` those of its transition, `targets` what each moves \
                  with the properties it takes, and `eases` the eases; `chimes` the kinds of chime the person may turn \
                  on in the window, each with what sets it off; `limits` are its caps by name; `lacks`, \
                  when there, the Symbios family's content the running canvas was built without, each with its \
                  Cargo feature. `from` says \
                  what the command line reads a kind from, and `options` what `canvas item put` takes for it; a \
                  control has no `options`, as only a document or a patch puts one, and a kind with neither is one \
                  this command line cannot put. A kind or a field is in a canvas \
                  from the build its `since` names on. `only_command_line_knows` lists what this command line has \
                  that the running canvas lacks: `canvas restart` starts the canvas that came with this command line, \
                  which has it, and while boards are in use, a restart is the person's call",
        "requests": description.requests,
        "item": description.item,
        "kinds": kinds,
        "live": every,
        "layout": description.layout,
        "apply": description.apply,
        "changes": description.changes,
        "values": description.values,
        "event": description.event,
        "events": description.events,
        "actions": description.actions,
        "triggers": description.triggers,
        "key_names": description.key_names,
        "operators": description.operators,
        "tracks": description.tracks,
        "transitions": description.transitions,
        "targets": description.targets,
        "eases": description.eases,
        "chimes": description.chimes,
        "limits": description.limits,
    });
    let mut head = json!({
        "described_by": printed["described_by"],
        "build": printed["build"],
        "command_line_build": printed["command_line_build"],
        "protocol": printed["protocol"],
    });
    match note {
        None => printed["only_command_line_knows"] = json!(known::known_only_here(&description)),
        Some(note) => {
            printed["note"] = json!(note);
            head["note"] = json!(note);
        }
    }
    if !description.lacks.is_empty() {
        printed["lacks"] = json!(description.lacks);
        head["lacks"] = json!(description.lacks);
    }
    match asked {
        Asked::All => Ok(printed),
        Asked::Index => {
            head["about"] = json!(INDEX_ABOUT);
            head["kinds"] = printed["kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|kind| json!({"kind": kind["kind"], "shows": kind["shows"]}))
                .collect();
            head["parts"] = json!(PARTS.map(|(part, _)| part));
            if let Some(only) = printed.get("only_command_line_knows") {
                head["only_command_line_knows"] = only.clone();
            }
            Ok(head)
        }
        Asked::One(name) => {
            if let Some(kind) = printed["kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|kind| kind["kind"] == name)
            {
                head["about"] = json!(KIND_ABOUT);
                head["kind"] = kind.clone();
                return Ok(head);
            }
            let Some((part, about)) = PARTS.iter().find(|(part, _)| *part == name) else {
                return Err(Failure::new(
                    Code::BadArguments,
                    format!("the canvas knows no kind and no part `{name}`"),
                    "run `canvas kinds` for the kinds and the parts it knows",
                ));
            };
            head["about"] = json!(about);
            head[*part] = printed[*part].clone();
            Ok(head)
        }
    }
}

/// What `canvas kinds` prints (canvas #76).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked<'a> {
    /// The kinds, a line each with what each shows, and the names of the other parts.
    Index,
    /// One kind, or one part, by its name.
    One(&'a str),
    /// Everything at once.
    All,
}

/// What the index of `canvas kinds` says it is.
const INDEX_ABOUT: &str = "what the canvas knows: the running one's, as it describes itself, or the one's that came \
                           with this command line when none does, as `described_by` says, with a `note` that says \
                           why. `kinds` are the kinds an item can be, each with what it shows: `canvas kinds <kind>` \
                           gives one whole. `parts` are the rest of what it knows, each by `canvas kinds <part>`, and \
                           `canvas kinds --all` gives everything at once";

/// What `canvas kinds <kind>` says a kind is.
const KIND_ABOUT: &str = "one kind an item can be: `fields` are the JSON of its content in an `item_put` call, \
                          `limits` its caps, and `live` the properties an item of the kind may work out from the \
                          board's state, beside those every kind has, which `canvas kinds live` gives; `from` says what \
                          the \
                          command line reads it from, and `options` what `canvas item put` takes for it, which a \
                          control lacks, as only a document or a patch puts one. A kind or a field is in a canvas from \
                          the build its `since` names on";

/// The parts of what the canvas knows beside its kinds, each by its name with what it is.
pub(crate) const PARTS: [(&str, &str); 19] = [
    ("requests", "the requests the canvas answers"),
    (
        "item",
        "the fields of an item, beside its content, as an `item_put` call carries it",
    ),
    (
        "live",
        "the live properties every kind has, each an expression of the board's values, said once: each kind's \
         `live` gives its own",
    ),
    ("layout", "the keys of a layout's node"),
    ("apply", "the fields of a `board_apply` beside its board"),
    ("changes", "the changes of a `board_patch`"),
    ("values", "the types of a value of a board's state"),
    ("event", "the fields every event has"),
    (
        "events",
        "the kinds of event the canvas sends, each with its payload's fields, which `canvas events` prints",
    ),
    ("actions", "the keys of an action a board runs by itself"),
    (
        "triggers",
        "what runs actions: an item's `do`, and a document's `keys` and `when`",
    ),
    ("key_names", "the keys a document's `keys` may bind"),
    (
        "operators",
        "the operators of an expression, which an item's `live` and each kind's `live` properties are worked out by",
    ),
    ("tracks", "the fields of a document's track"),
    ("transitions", "the fields of a document's transition"),
    (
        "targets",
        "what a track or a transition moves, with the properties each takes: those of any item once, under `item`",
    ),
    ("eases", "the eases of a track or a transition"),
    (
        "chimes",
        "the kinds of chime the person may turn on in the window, each with what sets it off",
    ),
    ("limits", "the canvas's caps by name"),
];

/// The bytes of the file at `path`, or of stdin when there is none, and where they came from. Reading stops one byte
/// past `most`, so that a caller refuses what is too large without reading it all.
pub(crate) fn read_up_to(
    path: Option<&str>,
    most: usize,
    env: &Env,
) -> Result<(Vec<u8>, String), Failure> {
    let most = u64::try_from(most).unwrap_or(u64::MAX).saturating_add(1);
    match path {
        Some(path) => {
            let unreadable = |error: std::io::Error| {
                Failure::new(
                    Code::Io,
                    format!("could not read {path}: {error}"),
                    "check the path; a relative one starts in the directory the command runs in",
                )
            };
            let mut bytes = Vec::new();
            File::open(Path::new(path))
                .and_then(|file| file.take(most).read_to_end(&mut bytes))
                .map_err(unreadable)?;
            Ok((bytes, path.to_owned()))
        }
        None => {
            let bytes = env.read_input(most).map_err(|error| {
                Failure::new(
                    Code::Io,
                    format!("could not read stdin: {error}"),
                    "pass it with --file instead",
                )
            })?;
            Ok((bytes, "stdin".to_owned()))
        }
    }
}

/// The bytes of a content: the file at `path`, or stdin when there is none. Reading stops past
/// [`MAX_CONTENT_BYTES`], which a text, a Markdown source, a table, a styled text, a code view and a drawing keep to,
/// and so does an image carried in its item, so that a file too large is refused without reading it all.
pub fn read(path: Option<&str>, env: &Env) -> Result<Vec<u8>, Failure> {
    read_within(
        path,
        u64::try_from(MAX_CONTENT_BYTES).unwrap_or(u64::MAX),
        env,
    )
}

/// The bytes of a content of up to `most` bytes, the most its kind may hold ([`most_bytes`]): the file at `path`, or
/// stdin when there is none. Reading stops past `most`, so that a file too large is refused without reading it all.
pub fn read_within(path: Option<&str>, most: u64, env: &Env) -> Result<Vec<u8>, Failure> {
    let (bytes, from) = read_up_to(path, usize::try_from(most).unwrap_or(usize::MAX), env)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > most {
        let hint = if most > u64::try_from(MAX_CONTENT_BYTES).unwrap_or(u64::MAX) {
            "show less at once: scale an image down, shorten a sound, or decimate a model"
        } else {
            "show less at once: split a text or a table over several items, or scale an image down"
        };
        return Err(Failure::new(
            Code::TooLarge,
            format!("{from} holds more than the {most} bytes a content of its kind may hold"),
            hint,
        ));
    }
    Ok(bytes)
}

/// The most bytes the canvas's store keeps of a content the command line reads as `kind` (canvas #60): a picture's
/// file, a sound's, a model's ([`MODEL`]) and a file beside a glTF ([`BESIDE`]) up to [`MAX_PARTED_BYTES`], which the
/// command line puts in parts; any other kind up to [`MAX_CONTENT_BYTES`] ([`Kind::most_bytes`]).
pub fn most_bytes(kind: &str) -> u64 {
    match kind {
        MODEL | BESIDE => MAX_PARTED_BYTES,
        _ => Kind::named(kind).map_or(
            u64::try_from(MAX_CONTENT_BYTES).unwrap_or(u64::MAX),
            Kind::most_bytes,
        ),
    }
}

/// A board's layout, read from the file at `path` or from stdin: the JSON of its outermost node, or `null` for the
/// default, one column. Its shape is checked as the canvas checks it ([`Node::check`]); whether the items it names
/// are on the board, the canvas checks. Reading stops past [`MAX_SMALL_LINE_BYTES`], the most the call may carry.
pub fn layout(path: Option<&str>, env: &Env) -> Result<Option<Node>, Failure> {
    let (bytes, from) = read_up_to(path, MAX_SMALL_LINE_BYTES, env)?;
    if bytes.len() > MAX_SMALL_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "{from} holds more than the {MAX_SMALL_LINE_BYTES} bytes a layout's call may carry"
            ),
            "lay out fewer items one by one: the items a layout does not name follow below it",
        ));
    }
    let json = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&bytes);
    let layout: Option<Node> = serde_json::from_slice(json).map_err(|error| {
        Failure::new(
            Code::BadLayout,
            format!("the layout in {from} does not read: {error}"),
            "write it as JSON: each node an object with one of `row`, `column` or `item`, and a `weight` if it \
             needs one, such as {\"row\": [{\"item\": \"before\"}, {\"item\": \"after\"}]}; `canvas help \
             layout set` says more",
        )
    })?;
    if let Some(layout) = &layout {
        layout.check()?;
    }
    Ok(layout)
}

/// The content of `kind`, read from the file at `path` or from stdin, and checked as the canvas will check it, so
/// that a content it would refuse is not sent. The kind and `alt` are checked before anything is read.
pub fn load(
    kind: &str,
    path: Option<&str>,
    alt: Option<&str>,
    env: &Env,
) -> Result<Content, Failure> {
    check_kind(kind, alt)?;
    content(kind, read(path, env)?, alt)
}

/// The bytes of the content of `kind`, read from the file at `path` or from stdin, as the canvas's store keeps them,
/// checked as the canvas will check them first, so that a content it would refuse is not sent: for a sound (canvas
/// #30), the file's own bytes, whose header is read as the canvas reads it ([`read_sound`]); for an image, the file's
/// own bytes, a PNG or a JPEG by its first bytes, as an image carried in its item is checked; for a scene's model,
/// [`MODEL`] (canvas #22), its bytes as [`load_model`] reads them, a glTF's with the store names of the files beside
/// it, which this does not put; for any other kind, its content's bytes as the store keeps them
/// ([`Content::stored`]). A sound, an image and a model are read up to [`MAX_PARTED_BYTES`], as the command line puts
/// them in parts past [`MAX_CONTENT_BYTES`] (canvas #60); any other kind up to [`MAX_CONTENT_BYTES`].
pub fn load_stored(
    kind: &str,
    path: Option<&str>,
    alt: Option<&str>,
    env: &Env,
) -> Result<Vec<u8>, Failure> {
    if kind == MODEL {
        if alt.is_some() {
            return Err(Failure::new(
                Code::BadArguments,
                "`--alt` is for an image, and this content is a model",
                "leave --alt out",
            ));
        }
        return Ok(load_model(path, env)?.bytes);
    }
    if kind == "sound" {
        check_kind(kind, alt)?;
        let bytes = read_within(path, most_bytes(kind), env)?;
        read_sound(&bytes)?;
        return Ok(bytes);
    }
    if kind == "image" {
        check_kind(kind, alt)?;
        let bytes = read_within(path, most_bytes(kind), env)?;
        if ImageFormat::sniff(&bytes).is_none() {
            return Err(Failure::new(
                Code::BadContent,
                "the image is neither a PNG nor a JPEG",
                "convert it to PNG or JPEG first",
            ));
        }
        return Ok(bytes);
    }
    Ok(load(kind, path, alt, env)?.stored()?.into_owned())
}

/// A model read for its put ([`load_model`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRead {
    /// Its bytes as the store keeps them: a GLB's or a self-contained glTF's own, or a glTF's JSON with the store name
    /// of each file beside it in place of the file's URI.
    pub bytes: Vec<u8>,
    /// The files beside a glTF that it names, each once, in the order the model first names them: the store must hold
    /// them before a scene shows the model.
    pub beside: Vec<Beside>,
}

/// A file beside a glTF, which the glTF names by a path in its folder: put as plain content, its bytes its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Beside {
    /// The hash of its bytes, by which the rewritten glTF names it.
    pub hash: ContentHash,
    /// Its path: the glTF's folder joined with the path the glTF gives.
    pub path: String,
}

/// The model file at `path`, or stdin, read and checked as the canvas reads a model ([`read_model`]), for its put. A
/// GLB, and a glTF whose buffers and images are inside it or in `data:` URIs, are their own bytes. A glTF that names
/// files beside it (owner, canvas #22): each `uri` of its `buffers` and `images` that is not `data:` is
/// percent-decoded, as glTF's URIs are encoded, and refused when it is a URL or has a scheme, starts with `/`, holds a
/// `..` segment or a backslash, or is empty, as the command line follows paths inside the glTF's folder and its
/// subfolders alone, and refused too when a link, the file's or a folder's on its path, leads its real path out of
/// the folder's real path, as a model folder from elsewhere may hold one; then the file is read from that folder, up
/// to the cap of a content put in parts, and named by its store name, `<hash>.bin` for a buffer and `<hash>.png` or `<hash>.jpg` for an
/// image by its first bytes ([`ModelFile`]), in place of the URI. A file named twice is read once. The model's check
/// then reads the files again, one at a time, each as its hash says. A glTF from stdin has no folder, and one that
/// names files beside it is refused. The model's file and each file beside it are read up to [`MAX_PARTED_BYTES`],
/// and its JSON is checked to keep to [`MAX_CONTENT_BYTES`] before it is read ([`check_model_size`], canvas #60).
pub fn load_model(path: Option<&str>, env: &Env) -> Result<ModelRead, Failure> {
    let bytes = read_within(path, MAX_PARTED_BYTES, env)?;
    check_model_size(&bytes)?;
    // A GLB, or JSON that does not read as a glTF's lists, is checked as it is: the check says what is wrong with it.
    let named = (!bytes.starts_with(b"glTF"))
        .then(|| serde_json::from_slice::<UriLists>(&bytes).ok())
        .flatten()
        .filter(UriLists::names_files);
    let Some(named) = named else {
        read_model(&bytes, &mut no_files)?;
        return Ok(ModelRead {
            bytes,
            beside: Vec::new(),
        });
    };
    let Some(path) = path else {
        return Err(Failure::new(
            Code::BadContent,
            "the glTF from stdin names files beside it, which the command line finds only in the folder of a .gltf it \
             reads from a file",
            format!("give the .gltf's path, or {PACK_HINT}"),
        ));
    };
    let folder = Path::new(path).parent().unwrap_or(Path::new(""));
    // The folder's real path, its links followed, under which every file the glTF names must really be.
    let real_folder = std::fs::canonicalize(if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    })
    .map_err(|error| {
        Failure::new(
            Code::Io,
            format!("the folder of {path} could not be read: {error}"),
            "put the model's files beside it, at the paths it names, or pack it into one GLB",
        )
    })?;
    let out_of_folder = |place: &str, uri: &str, why: &str| {
        Failure::new(
            Code::BadContent,
            format!("the model's `{place}` names `{uri}`, {why}"),
            format!(
                "copy the file beside the model, into its folder or a subfolder, or {PACK_HINT}"
            ),
        )
    };
    let mut read_once: HashMap<String, (ContentHash, Option<ImageFormat>)> = HashMap::new();
    let mut beside = Vec::new();
    let mut names = |list: &[UriOf],
                     what: &str,
                     image: bool|
     -> Result<Vec<Option<String>>, Failure> {
        let mut names = Vec::with_capacity(list.len());
        for (index, item) in list.iter().enumerate() {
            let place = format!("{what}[{index}]");
            let Some(uri) = item.uri.as_deref().filter(|uri| !uri.starts_with("data:")) else {
                names.push(None);
                continue;
            };
            let relative = relative_path(uri).map_err(|why| out_of_folder(&place, uri, why))?;
            let joined = folder.join(&relative);
            // A link, the file's or a folder's on its path, may lead out of the folder that the path stays in: the
            // file's real path must be under the folder's. One that cannot be resolved, a file that is not there, is
            // told as it is read.
            if let Ok(real) = std::fs::canonicalize(&joined)
                && !real.starts_with(&real_folder)
            {
                return Err(out_of_folder(
                    &place,
                    uri,
                    &format!(
                        "a path that leads out of the model's folder through a link, to {}, and the command line \
                         reads a model's files from its folder and its subfolders alone",
                        real.display()
                    ),
                ));
            }
            let file = joined.to_string_lossy().into_owned();
            let (hash, format) = match read_once.get(&file) {
                Some(known) => known.clone(),
                None => {
                    let bytes = read_beside(&file, &place)?;
                    let known = (ContentHash::of(&bytes), ImageFormat::sniff(&bytes));
                    beside.push(Beside {
                        hash: known.0.clone(),
                        path: file.clone(),
                    });
                    read_once.insert(file.clone(), known.clone());
                    known
                }
            };
            let used = if image {
                let Some(format) = format else {
                    return Err(Failure::new(
                        Code::BadContent,
                        format!(
                            "the model's `{place}` names `{uri}`, which is neither a PNG nor a JPEG, and the canvas \
                             shows a model's images in PNG or JPEG"
                        ),
                        "export the model with its images as PNG or JPEG, such as with Blender's glTF Separate \
                         (.gltf + .bin + textures) export, its Images set to Automatic or JPEG",
                    ));
                };
                ModelFile::Image(format)
            } else {
                ModelFile::Buffer
            };
            names.push(Some(used.name(&hash)));
        }
        Ok(names)
    };
    let buffers = names(&named.buffers, "buffers", false)?;
    let images = names(&named.images, "images", true)?;
    // A file named by more than one path, or as a buffer and an image, is one content, put once.
    let mut kept = std::collections::HashSet::new();
    beside.retain(|file| kept.insert(file.hash.clone()));
    let bytes = with_names(&bytes, &buffers, &images)?;
    let paths: HashMap<ContentHash, String> = beside
        .iter()
        .map(|file| (file.hash.clone(), file.path.clone()))
        .collect();
    read_model(&bytes, &mut |hash: &ContentHash| {
        let Some(path) = paths.get(hash) else {
            return Ok(None);
        };
        let bytes = read_beside(path, "")?;
        if ContentHash::of(&bytes) != *hash {
            return Err(Failure::new(
                Code::Io,
                format!("{path} changed while the command read it"),
                "put the model again once its files are written",
            ));
        }
        Ok(Some(bytes))
    })?;
    Ok(ModelRead { bytes, beside })
}

/// How a model that names files the command line does not follow is packed into one file.
const PACK_HINT: &str = "pack it into one GLB: Blender's glTF Binary (.glb) export, or `gltf-transform copy model.gltf \
                         model.glb`";

/// The bytes of the file beside a glTF at `path`, which the model's `place` names (none when it is read again for the
/// check), as a content: a file on disk, as a pipe could keep the command waiting, of at most [`MAX_PARTED_BYTES`],
/// which the command line puts in parts past [`MAX_CONTENT_BYTES`] (canvas #60).
fn read_beside(path: &str, place: &str) -> Result<Vec<u8>, Failure> {
    let named = if place.is_empty() {
        String::new()
    } else {
        format!("the model's `{place}` names {path}, and ")
    };
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(Failure::new(
                Code::Io,
                format!("{named}{path} is not a file on disk"),
                "name the model's files by their paths in its folder",
            ));
        }
        Err(error) => {
            return Err(Failure::new(
                Code::Io,
                format!("{named}{path} could not be read: {error}"),
                "put the model's files beside it, at the paths it names, or pack it into one GLB",
            ));
        }
    }
    read_within(Some(path), MAX_PARTED_BYTES, &Env::default())
}

/// The path a `uri` of a glTF that is not `data:` gives, percent-decoded, relative to the glTF's folder; or why the
/// command line does not follow it: a scheme, such as a URL's, a path that starts with `/`, a `..` segment or a
/// backslash, which could leave the folder, an empty one, or one whose `%` escapes do not decode to UTF-8.
fn relative_path(uri: &str) -> Result<String, &'static str> {
    let scheme = uri.split_once(':').is_some_and(|(before, _)| {
        before.starts_with(|first: char| first.is_ascii_alphabetic())
            && before
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if scheme {
        return Err("a URL, and the command line never fetches one");
    }
    let mut bytes = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let digit = |at: usize| {
                after
                    .get(at)
                    .and_then(|digit| char::from(*digit).to_digit(16))
            };
            let (Some(high), Some(low)) = (digit(0), digit(1)) else {
                return Err("whose `%` is not followed by two hexadecimal digits");
            };
            // Two hexadecimal digits make a byte.
            bytes.push(u8::try_from(high * 16 + low).unwrap_or(0));
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    let path = String::from_utf8(bytes).map_err(|_| "whose `%` escapes do not decode to UTF-8")?;
    if path.is_empty() {
        Err("an empty path")
    } else if path.starts_with('/') {
        Err(
            "an absolute path, and the command line reads a model's files from its folder and its subfolders alone",
        )
    } else if path.contains('\\') {
        Err("a path with a backslash, and a glTF's paths are separated by `/`")
    } else if path.split('/').any(|segment| segment == "..") {
        Err(
            "a path that leaves the model's folder by `..`, and the command line reads a model's files from its \
             folder and its subfolders alone",
        )
    } else {
        Ok(path)
    }
}

/// The `uri` of each of a glTF's buffers and images, as [`load_model`] reads them before it reads the glTF whole.
#[derive(Deserialize)]
struct UriLists {
    #[serde(default)]
    buffers: Vec<UriOf>,
    #[serde(default)]
    images: Vec<UriOf>,
}

/// A buffer's or an image's `uri`.
#[derive(Deserialize)]
struct UriOf {
    uri: Option<String>,
}

impl UriLists {
    /// Whether a buffer or an image names a file, by a `uri` that is not `data:`.
    fn names_files(&self) -> bool {
        self.buffers.iter().chain(&self.images).any(|item| {
            item.uri
                .as_deref()
                .is_some_and(|uri| !uri.starts_with("data:"))
        })
    }
}

/// The members of a JSON object, each as its text, in their order.
struct Members<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Members<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MembersVisitor<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> Visitor<'de> for MembersVisitor<'a> {
            type Value = Members<'a>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members<'a>, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry::<String, &'de RawValue>()? {
                    members.push(member);
                }
                Ok(Members(members))
            }
        }
        deserializer.deserialize_map(MembersVisitor(std::marker::PhantomData))
    }
}

/// The glTF `json` with the `uri` of its buffers and images each the name `buffers` and `images` give at its index, a
/// store name, where they give one; its other members as their text, in their order.
fn with_names(
    json: &[u8],
    buffers: &[Option<String>],
    images: &[Option<String>],
) -> Result<Vec<u8>, Failure> {
    let unread = |error: serde_json::Error| {
        Failure::new(
            Code::BadContent,
            format!("the glTF does not read as JSON: {error}"),
            "export the model again",
        )
    };
    let Members(members) = serde_json::from_slice(json).map_err(unread)?;
    let mut out = b"{".to_vec();
    for (index, (key, raw)) in members.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        key.serialize(&mut serde_json::Serializer::new(&mut out))
            .map_err(unread)?;
        out.push(b':');
        let names = match key.as_str() {
            "buffers" => buffers,
            "images" => images,
            _ => {
                out.extend_from_slice(raw.get().as_bytes());
                continue;
            }
        };
        let mut list: Vec<Map<String, Value>> = serde_json::from_str(raw.get()).map_err(unread)?;
        for (item, name) in list.iter_mut().zip(names) {
            if let Some(name) = name {
                item.insert("uri".to_owned(), json!(name));
            }
        }
        serde_json::to_writer(&mut out, &list).map_err(unread)?;
    }
    out.push(b'}');
    Ok(out)
}

/// A sound item's content that plays the file the canvas's store holds as `hash`, with none of a sound's own fields:
/// `label`, `loop` and `volume` are as when not given.
pub fn stored_sound(hash: ContentHash) -> Content {
    Content::Sound(Sound {
        source: SoundSource::Stored(hash),
        label: None,
        looped: false,
        volume: None,
    })
}

/// A table read from a file or stdin ([`load_table`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ReadTable {
    /// Its columns' names.
    pub columns: Vec<String>,
    /// Its rows.
    pub rows: Vec<Vec<Cell>>,
    /// The line of the file each row starts on when it is CSV, counted from 1 as an editor counts them; `None` for the
    /// JSON of a table, which has no lines of rows.
    pub lines: Option<Vec<usize>>,
}

/// A table read from the file at `path` or from stdin as [`load`] reads one, with the line of the file each row
/// starts on when it is CSV, so that a problem with a row can be said where the file has it.
pub fn load_table(path: Option<&str>, env: &Env) -> Result<ReadTable, Failure> {
    let bytes = read(path, env)?;
    let lines = std::str::from_utf8(&bytes)
        .ok()
        .map(|text| text.strip_prefix('\u{feff}').unwrap_or(text))
        .filter(|text| !text.trim_start().starts_with('{'))
        .and_then(|text| records(text).ok())
        .map(|records| records.iter().skip(1).map(|(line, _)| *line).collect());
    match content("table", bytes, None)? {
        Content::Table { columns, rows } => Ok(ReadTable {
            columns,
            rows,
            lines,
        }),
        _ => Err(Failure::new(
            Code::Internal,
            "the table was read as another kind",
            "this is a bug in the command line: report it with the command",
        )),
    }
}

/// An item's content of `kind` named by its hash, `hash`, as one the canvas's store holds, which the canvas checks as
/// the kind. The kind, `alt` and the hash are checked here.
pub fn named(kind: &str, hash: &str, alt: Option<&str>) -> Result<Content, Failure> {
    check_kind(kind, alt)?;
    let hash = hash.parse::<ContentHash>().map_err(|error| {
        let mut failure = Failure::from(error);
        failure.message = format!("`{hash}` is not a hash: {}", failure.message);
        failure
    })?;
    let kind = Kind::named(kind).ok_or_else(|| {
        Failure::new(
            Code::Internal,
            format!("this command line knows the kind `{kind}` and cannot name it"),
            "this is a bug in the command line: report it with the command",
        )
    })?;
    if kind == Kind::Sound {
        return Ok(stored_sound(hash));
    }
    Ok(Content::Stored {
        kind,
        hash,
        alt: alt.map(str::to_owned),
    })
}

/// Whether `kind` is one that a file holds, and `alt`, which is for an image only, fits it: a control is in no file,
/// and nor is a feed, which holds no content.
fn check_kind(kind: &str, alt: Option<&str>) -> Result<(), Failure> {
    if kind == "feed" {
        return Err(Failure::new(
            Code::BadArguments,
            "a feed holds no content, so no file holds one",
            "give a feed its fields in an item's content, in a document (`canvas board apply`) or a patch \
             (`canvas board patch`); `canvas chat` writes a board of one",
        ));
    }
    if kind == "scene" {
        return Err(Failure::new(
            Code::BadArguments,
            "a scene is held as it is put, its models named by their hashes, so the store keeps none, and no hash \
             or file names one in its place",
            "put a scene from its JSON with `canvas item put <board> <item> --kind scene --file scene.json`, or give \
             its fields in an item's content in a document or a patch; each node's `file` names a GLB, which the \
             command line keeps first, and `canvas content put --kind model --file chair.glb` keeps one and \
             answers its hash",
        ));
    }
    if kind == MODEL {
        return Err(Failure::new(
            Code::BadArguments,
            "a model is no item's kind: a scene's node shows it",
            "show a model alone with `canvas show chair.glb`, or name it in a scene's node, by its `file` or by the \
             hash `canvas content put --kind model --file chair.glb` answers",
        ));
    }
    if Control::KINDS.contains(&kind) {
        return Err(Failure::new(
            Code::BadArguments,
            format!("a {kind} is a control, which no file holds"),
            format!(
                "give a control its fields in an item's content, in a document (`canvas board apply`) or a patch \
                 (`canvas board patch`); `canvas kinds {kind}` gives its fields"
            ),
        ));
    }
    if !Content::KINDS.contains(&kind) {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "there is no kind `{kind}`: an item is one of {}",
                Content::KINDS.join(", ")
            ),
            "run `canvas kinds` for the kinds, a line each, and `canvas kinds <kind>` for what one takes",
        ));
    }
    if alt.is_some() && kind != "image" {
        return Err(Failure::new(
            Code::BadArguments,
            format!("`--alt` is for an image, and this item is a {kind}"),
            "leave --alt out, or put an image",
        ));
    }
    Ok(())
}

/// A model file a scene's node names, read and checked as the canvas checks a model, by its hash.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeFile {
    /// The hash of the file's bytes, which the node names as its `model`.
    pub hash: ContentHash,
    /// The path, as the node gives it.
    pub path: String,
    /// The node's `file`, in the content: `content.nodes[2].file`.
    pub at: String,
    /// The files beside a glTF that it names, which the store must hold too ([`load_model`]).
    pub beside: Vec<Beside>,
}

/// Each model file the nodes of the scene `content`, its JSON, name in place of a `model`, its groups' nodes among
/// them, read and checked as the canvas checks a model ([`read_model`]), and named by its hash in its node's `model`,
/// in the order of the nodes, a group's before what it holds, each with the files beside it that a glTF names
/// ([`load_model`]); a node that gives both, or a `file` that is no string, is refused, and so is a file that does not
/// read or is not a model the canvas shows, at its node. Each distinct path is read once, however many nodes name it.
/// What else the scene holds is read with it after, and checked before it, with [`stand_in_files`]. A relative path
/// starts in the directory the command runs in.
pub fn scene_files(content: &mut Value, env: &Env) -> Result<Vec<NodeFile>, Failure> {
    let mut files = Vec::new();
    let mut read: HashMap<String, (ContentHash, Vec<Beside>)> = HashMap::new();
    let mut model = |path: &str, at: &str| -> Result<(ContentHash, Vec<Beside>), Failure> {
        if let Some(known) = read.get(path) {
            return Ok(known.clone());
        }
        let model = load_model(Some(path), env).map_err(|failure| Failure {
            message: format!("`{at}`, {path}: {}", failure.message),
            ..failure
        })?;
        let known = (ContentHash::of(&model.bytes), model.beside);
        read.insert(path.to_owned(), known.clone());
        Ok(known)
    };
    if let Some(nodes) = content.get_mut("nodes").and_then(Value::as_array_mut) {
        node_files(nodes, "content.nodes", 0, &mut model, &mut files)?;
    }
    Ok(files)
}

/// Names each model file the nodes of the scene `content`, its JSON, name in place of a `model` by a stand-in hash,
/// that of its path, reading no file, so that the scene can be checked as the canvas checks it before any file is
/// read: a scene of 800,000 nodes that name one file is refused for its nodes, not read 800,000 times. A node that
/// gives both, or a `file` that is no string, is refused, as [`scene_files`] refuses it.
pub fn stand_in_files(content: &mut Value) -> Result<(), Failure> {
    let mut stand_in = |path: &str, _: &str| -> Result<(ContentHash, Vec<Beside>), Failure> {
        Ok((ContentHash::of(path.as_bytes()), Vec::new()))
    };
    if let Some(nodes) = content.get_mut("nodes").and_then(Value::as_array_mut) {
        node_files(nodes, "content.nodes", 0, &mut stand_in, &mut Vec::new())?;
    }
    Ok(())
}

/// The model files of `nodes`, at `place`, inside `depth` groups, into `files`, as [`scene_files`] reads them, `model`
/// naming the file at a path, given with the place of its node's `file`, by a hash, with the files beside it. Groups
/// deeper than a scene's nodes go are left for the scene's own check to refuse.
fn node_files(
    nodes: &mut [Value],
    place: &str,
    depth: usize,
    model: &mut impl FnMut(&str, &str) -> Result<(ContentHash, Vec<Beside>), Failure>,
    files: &mut Vec<NodeFile>,
) -> Result<(), Failure> {
    for (index, node) in nodes.iter_mut().enumerate() {
        let Some(node) = node.as_object_mut() else {
            continue;
        };
        let here = format!("{place}[{index}]");
        if let Some(file) = node.remove("file") {
            let at = format!("{here}.file");
            let Value::String(path) = file else {
                return Err(Failure::new(
                    Code::BadDocument,
                    format!("`{at}` is a path, as a string, not {file}"),
                    "give the path of a GLB or a glTF",
                ));
            };
            if node.contains_key("model") {
                return Err(Failure::new(
                    Code::BadDocument,
                    format!("`{here}` gives both `file` and `model`, and a node shows one model"),
                    "give `file`, the path of a GLB or a glTF, which the command line keeps in the canvas's store \
                     first, or `model`, the hash of one the store keeps",
                ));
            }
            let (hash, beside) = model(&path, &at)?;
            node.insert("model".to_owned(), json!(hash.as_str()));
            files.push(NodeFile {
                hash,
                path,
                at,
                beside,
            });
        }
        if depth < MAX_GROUP_DEPTH
            && let Some(held) = node.get_mut("group").and_then(Value::as_array_mut)
        {
            node_files(held, &format!("{here}.group"), depth + 1, model, files)?;
        }
    }
    Ok(())
}

/// Where a file may stand in for a field of grown content (M6): the object it is given in, the field it fills, and
/// whether it fills it with the file's text, or with the JSON the file holds.
const FILED: [(&str, &str, bool); 5] = [
    ("plant", "source", true),
    ("building", "rules", true),
    ("avatar", "record", false),
    ("texture", "config", false),
    ("synth", "patch", false),
];

/// The most files a content's grown fields name: as many as a scene grows nodes and holds textures.
const MOST_FILED: usize = symbios_canvas_protocol::grown::MAX_SCENE_GROWN
    + symbios_canvas_protocol::grown::MAX_SCENE_TEXTURES;

/// Reads into the content `content`, its JSON, each file a field of grown content names (M6): a `file` in a scene
/// node's `plant` or `building` fills its `source` or its `rules` with the file's text, one in its `avatar` or its
/// `texture` its `record` or its `config` with the JSON the file holds, its groups' nodes among them; and one in a
/// sound's `synth` its `patch`. Each file is read once, however many fields name it, and at most
/// [`MAX_GROWN_TEXT`](symbios_canvas_protocol::grown::MAX_GROWN_TEXT) of it; a field that gives both `file` and what it
/// fills, a `file` that is no string, a file that does not read, past that size, and one whose JSON does not read are
/// refused, at its place, and so are more than [`MOST_FILED`] files. A relative path starts in the directory the
/// command runs in.
pub fn inline_files(content: &mut Value, env: &Env) -> Result<(), Failure> {
    let mut read: HashMap<String, Vec<u8>> = HashMap::new();
    let mut named = 0;
    let mut fill = |given: &mut Map<String, Value>, at: &str, (field, text): (&str, bool)| {
        let Some(file) = given.remove("file") else {
            return Ok(());
        };
        let Value::String(path) = file else {
            return Err(Failure::new(
                Code::BadDocument,
                format!("`{at}.file` is a path, as a string, not {file}"),
                format!("give the path of the file that holds its `{field}`"),
            ));
        };
        if given.contains_key(field) {
            return Err(Failure::new(
                Code::BadDocument,
                format!("`{at}` gives both `file` and `{field}`"),
                format!("give `{field}` or `file`, the path of a file that holds it, not both"),
            ));
        }
        named += 1;
        if named > MOST_FILED {
            return Err(Failure::new(
                Code::TooLarge,
                format!("the content names more than {MOST_FILED} files of grown content"),
                "grow fewer nodes, and texture fewer, in one scene, or split them over several items",
            ));
        }
        let bytes = match read.get(&path) {
            Some(bytes) => bytes.clone(),
            None => {
                let most = symbios_canvas_protocol::grown::MAX_GROWN_TEXT;
                let bytes = read_within(Some(&path), u64::try_from(most).unwrap_or(u64::MAX), env)
                    .map_err(|failure| Failure {
                        message: format!("`{at}.file`, {path}: {}", failure.message),
                        ..failure
                    })?;
                read.insert(path.clone(), bytes.clone());
                bytes
            }
        };
        let filled = if text {
            String::from_utf8(bytes).map(Value::String).map_err(|_| {
                Failure::new(
                    Code::BadContent,
                    format!("`{at}.file`, {path}: the file is not UTF-8 text"),
                    format!("give its `{field}` as text in UTF-8"),
                )
            })?
        } else {
            serde_json::from_slice(without_bom(&bytes)).map_err(|error| {
                Failure::new(
                    Code::BadContent,
                    format!("`{at}.file`, {path}: the file is not JSON: {error}"),
                    format!("give its `{field}` as JSON, as its crate writes it"),
                )
            })?
        };
        given.insert(field.to_owned(), filled);
        Ok(())
    };
    let Some(fields) = content.as_object_mut() else {
        return Ok(());
    };
    if let Some(Value::Object(synth)) = fields.get_mut("synth") {
        fill(synth, "content.synth", ("patch", false))?;
    }
    if let Some(Value::Array(nodes)) = fields.get_mut("nodes") {
        filed_nodes(nodes, "content.nodes", 0, &mut fill)?;
    }
    Ok(())
}

/// Fills the grown fields of `nodes`, at `place`, inside `depth` groups, as [`inline_files`] does, with `fill`, which
/// takes the object, its place and what it fills. Groups deeper than a scene's nodes go are left for the scene's own
/// check to refuse.
fn filed_nodes(
    nodes: &mut [Value],
    place: &str,
    depth: usize,
    fill: &mut impl FnMut(&mut Map<String, Value>, &str, (&str, bool)) -> Result<(), Failure>,
) -> Result<(), Failure> {
    for (index, node) in nodes.iter_mut().enumerate() {
        let Some(node) = node.as_object_mut() else {
            continue;
        };
        let here = format!("{place}[{index}]");
        for (key, field, text) in FILED {
            if let Some(Value::Object(given)) = node.get_mut(key) {
                fill(given, &format!("{here}.{key}"), (field, text))?;
            }
        }
        if depth < MAX_GROUP_DEPTH
            && let Some(held) = node.get_mut("group").and_then(Value::as_array_mut)
        {
            filed_nodes(held, &format!("{here}.group"), depth + 1, fill)?;
        }
    }
    Ok(())
}

/// A scene's content read from the file at `path` or from stdin: the JSON object of its fields, its grown content's
/// files read into it first ([`inline_files`]), checked as the canvas checks a scene but for its models, which the
/// canvas reads from its store, before any model file is read ([`stand_in_files`]), and then its nodes' model files
/// read and named by their hashes ([`scene_files`]); with the model files, which the store must hold before the scene
/// is put.
pub fn load_scene(path: Option<&str>, env: &Env) -> Result<(Content, Vec<NodeFile>), Failure> {
    let bytes = read(path, env)?;
    let mut fields: Value = serde_json::from_slice(without_bom(&bytes))
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| {
            Failure::new(
                Code::BadContent,
                "the scene is not the JSON object of its fields",
                SCENE_HINT,
            )
        })?;
    let scene = |fields: Value| -> Result<Content, Failure> {
        let scene: Scene = serde_json::from_value(fields).map_err(|error| {
            Failure::new(
                Code::BadContent,
                format!("the scene does not read: {error}"),
                SCENE_HINT,
            )
        })?;
        let content = Content::Scene(Box::new(scene));
        content.check()?;
        Ok(content)
    };
    inline_files(&mut fields, env)?;
    let mut stood_in = fields.clone();
    stand_in_files(&mut stood_in)?;
    scene(stood_in)?;
    let files = scene_files(&mut fields, env)?;
    Ok((scene(fields)?, files))
}

/// What a scene's JSON that does not read is told to do.
const SCENE_HINT: &str = "write it as {\"nodes\": [{\"file\": \"chair.glb\", \"move\": [0, 0, 0]}], \"camera\": \
                          {\"yaw\": 30, \"pitch\": 20}}, of which only `nodes` is needed; `canvas kinds scene` \
                          gives a scene's fields";

/// The content of `kind` made from `bytes`, and checked as the canvas will check it.
fn content(kind: &str, bytes: Vec<u8>, alt: Option<&str>) -> Result<Content, Failure> {
    check_kind(kind, alt)?;
    let text = |bytes: Vec<u8>| {
        String::from_utf8(bytes).map_err(|error| {
            Failure::new(
                Code::BadContent,
                format!("the {kind} is not UTF-8: {error}; a {kind} is text in UTF-8"),
                "convert it to UTF-8 first, such as with iconv",
            )
        })
    };
    let content = match kind {
        // A sound's file is kept in the store and named by its hash: no content carries its bytes ([`load_stored`]).
        "sound" => {
            read_sound(&bytes)?;
            return Err(Failure::new(
                Code::Internal,
                "this command line read a sound's file as a content an item carries, and a sound's file is kept in \
                 the canvas's store and named by its hash",
                "this is a bug in the command line: report it with the command",
            ));
        }
        "text" => Content::Text { text: text(bytes)? },
        "markdown" => Content::Markdown {
            markdown: text(bytes)?,
        },
        "image" => Content::Image {
            image: Bytes(bytes),
            alt: alt.map(str::to_owned),
        },
        "table" => table(&text(bytes)?)?,
        // Read as the canvas reads one its store holds, its spans and lines counted as they are read.
        "styled" => Content::Styled {
            spans: read_styled(without_bom(&bytes))?,
        },
        "code" => Content::Code(read_code(without_bom(&bytes))?),
        "draw" => Content::Draw(read_draw(without_bom(&bytes))?),
        other => {
            return Err(Failure::new(
                Code::Internal,
                format!("this command line knows the kind `{other}` and cannot read it"),
                "this is a bug in the command line: report it with the command",
            ));
        }
    };
    content.check()?;
    Ok(content)
}

/// `bytes` without the byte order mark at their start, which some editors write.
fn without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes)
}

/// A table from the JSON object of its columns and rows, or else from CSV whose first record names the columns.
/// In CSV every cell is the text it holds, and an empty one is empty: nothing is read as a number, so the table
/// shows what the file says.
fn table(text: &str) -> Result<Content, Failure> {
    // A byte order mark at the start, which some editors write, is passed over before the format is told.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with('{') {
        let table: StoredTable = serde_json::from_str(text).map_err(|error| {
            Failure::new(
                Code::BadContent,
                format!("the table is not the JSON object of its columns and rows: {error}"),
                "write it as {\"columns\": [\"a\", \"b\"], \"rows\": [[1, \"x\"], [2, null]]}, or as CSV with a \
                 header row",
            )
        })?;
        return Ok(Content::Table {
            columns: table.columns,
            rows: table.rows,
        });
    }
    let mut records = csv(text)?.into_iter();
    let Some(columns) = records.next() else {
        return Err(Failure::new(
            Code::BadContent,
            "the table is empty: CSV needs a header row that names the columns",
            "put the columns' names on the first line, such as `build,seconds`",
        ));
    };
    let rows = records
        .map(|record| {
            record
                .into_iter()
                .map(|field| {
                    if field.is_empty() {
                        Cell::Empty
                    } else {
                        Cell::Text(field)
                    }
                })
                .collect()
        })
        .collect();
    Ok(Content::Table { columns, rows })
}

/// The records of CSV, as RFC 4180 writes them: fields split by commas, records by line ends (`\n` or `\r\n`), and a
/// field in double quotes may hold commas, line ends and doubled quotes. A line with nothing on it is no record, and
/// a byte order mark at the start is passed over.
fn csv(text: &str) -> Result<Vec<Vec<String>>, Failure> {
    Ok(records(text)?
        .into_iter()
        .map(|(_, record)| record)
        .collect())
}

/// The records of CSV, as [`csv`] reads them, each with the line it starts on, counted from 1.
fn records(text: &str) -> Result<Vec<(usize, Vec<String>)>, Failure> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    // Whether the record has begun: a line with nothing on it is no record.
    let mut begun = false;
    let mut quoted_from = None;
    let mut line = 1;
    // The line the record began on.
    let mut from = 1;
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if !begun {
            from = line;
        }
        if quoted_from.is_some() {
            match char {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted_from = None,
                _ => {
                    if char == '\n' {
                        line += 1;
                    }
                    field.push(char);
                }
            }
            continue;
        }
        match char {
            '"' if field.is_empty() => {
                quoted_from = Some(line);
                begun = true;
            }
            ',' => {
                record.push(std::mem::take(&mut field));
                begun = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                if begun {
                    record.push(std::mem::take(&mut field));
                    records.push((from, std::mem::take(&mut record)));
                }
                begun = false;
                line += 1;
            }
            _ => {
                field.push(char);
                begun = true;
            }
        }
    }
    if let Some(from) = quoted_from {
        return Err(Failure::new(
            Code::BadContent,
            format!("the CSV has a quoted field that does not end, from line {from}"),
            "close the field with a double quote, and write a quote inside a field as two",
        ));
    }
    if begun {
        record.push(field);
        records.push((from, record));
    }
    Ok(records)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::client::tests::TestDir;

    /// A GLB of one triangle, made here so that no binary file is kept with the tests, requiring the extensions
    /// `required`.
    pub(crate) fn triangle_glb(required: &[&str]) -> Vec<u8> {
        let mut bin = Vec::new();
        for at in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&at.to_le_bytes());
        }
        let mut json = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                           "min": [0, 0, 0], "max": [1, 1, 0]}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36}]
        });
        if !required.is_empty() {
            json["extensionsUsed"] = json!(required);
            json["extensionsRequired"] = json!(required);
        }
        let mut text = json.to_string().into_bytes();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let length = u32::try_from(12 + 8 + text.len() + 8 + bin.len()).unwrap();
        let mut file = b"glTF".to_vec();
        file.extend_from_slice(&2_u32.to_le_bytes());
        file.extend_from_slice(&length.to_le_bytes());
        file.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
        file.extend_from_slice(b"JSON");
        file.extend_from_slice(&text);
        file.extend_from_slice(&u32::try_from(bin.len()).unwrap().to_le_bytes());
        file.extend_from_slice(b"BIN\0");
        file.extend_from_slice(&bin);
        file
    }

    fn records(expected: &[&[&str]]) -> Vec<Vec<String>> {
        expected
            .iter()
            .map(|record| record.iter().map(|field| (*field).to_owned()).collect())
            .collect()
    }

    #[test]
    fn csv_is_read_as_rfc_4180_writes_it() {
        assert_eq!(
            csv("build,seconds\r\n0.26.1,48\r\n0.26.2,41\r\n").unwrap(),
            records(&[&["build", "seconds"], &["0.26.1", "48"], &["0.26.2", "41"]])
        );
        assert_eq!(
            csv("\u{feff}a,b\n\"one, two\",\"say \"\"hi\"\"\"\n\"two\nlines\",\n\nlast,x").unwrap(),
            records(&[
                &["a", "b"],
                &["one, two", "say \"hi\""],
                &["two\nlines", ""],
                &["last", "x"]
            ])
        );
        // Each record with the line it starts on: blank lines passed over, a quoted line end counted.
        let lines: Vec<usize> = super::records("a,b\n1,2\n\n\"x\ny\",3\r\n,4\n5,6")
            .unwrap()
            .iter()
            .map(|(line, _)| *line)
            .collect();
        assert_eq!(lines, [1, 2, 4, 6, 7]);
        let unended = csv("a,b\n\"open,1\n").unwrap_err();
        assert_eq!(unended.code, Code::BadContent);
        assert!(
            unended.message.contains("from line 2"),
            "{}",
            unended.message
        );
    }

    #[test]
    fn a_table_comes_from_csv_or_from_the_json_of_its_columns_and_rows() {
        let from_csv = content("table", b"build,note\n0.26.2,\n".to_vec(), None).unwrap();
        let from_json = content(
            "table",
            br#" {"columns": ["build", "note"], "rows": [["0.26.2", null]]}"#.to_vec(),
            None,
        )
        .unwrap();
        let marked = [
            "\u{feff}".as_bytes(),
            br#"{"columns": ["build", "note"], "rows": [["0.26.2", null]]}"#,
        ]
        .concat();
        let from_marked_json = content("table", marked, None).unwrap();

        let expected = Content::Table {
            columns: vec!["build".into(), "note".into()],
            rows: vec![vec![Cell::Text("0.26.2".into()), Cell::Empty]],
        };
        assert_eq!(from_csv, expected);
        assert_eq!(from_json, expected);
        assert_eq!(
            from_marked_json, expected,
            "a byte order mark does not make JSON into CSV"
        );
        let ragged = content("table", b"a,b\n1\n".to_vec(), None).unwrap_err();
        assert_eq!(ragged.code, Code::BadContent);
        assert!(
            ragged.message.contains("row 1 has 1 cells"),
            "{}",
            ragged.message
        );
    }

    #[test]
    fn a_content_the_canvas_would_refuse_is_refused_before_it_is_sent() {
        for (kind, bytes, alt, code, says) in [
            ("text", &b"caf\xe9"[..], None, Code::BadContent, "not UTF-8"),
            (
                "image",
                b"GIF89a",
                None,
                Code::BadContent,
                "neither a PNG nor a JPEG",
            ),
            (
                "text",
                b"x",
                Some("words"),
                Code::BadArguments,
                "`--alt` is for an image",
            ),
            (
                "chart",
                b"x",
                None,
                Code::BadArguments,
                "there is no kind `chart`",
            ),
            ("table", b"", None, Code::BadContent, "the table is empty"),
            (
                "table",
                b"{\"columns\": 1}",
                None,
                Code::BadContent,
                "not the JSON object",
            ),
        ] {
            let failure = content(kind, bytes.to_vec(), alt).unwrap_err();
            assert_eq!(failure.code, code, "{kind}: {}", failure.message);
            assert!(
                failure.message.contains(says),
                "{kind}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_styled_text_and_a_code_view_are_read_from_their_json_and_kept_as_the_canvas_keeps_them() {
        let styled = content(
            "styled",
            br#"{"spans": [{"text": "fn", "color": "purple", "strong": true}, {"text": " x"}]}"#
                .to_vec(),
            None,
        )
        .unwrap();
        let code = content(
            "code",
            br#"{"diff": true, "lines": [{"text": "a", "change": "removed"}, "b"], "first": 1}"#
                .to_vec(),
            None,
        )
        .unwrap();

        // Kept as a call that carries the same content keeps it, so that both sides name it by one hash.
        for (read, carried) in [
            (
                &styled,
                json!({"kind": "styled", "spans": [{"text": "fn", "color": "purple", "strong": true}, {"text": " x"}]}),
            ),
            (
                &code,
                json!({"kind": "code", "lines": [{"text": "a", "change": "removed"}, "b"], "diff": true}),
            ),
        ] {
            let carried: Content = serde_json::from_value(carried).unwrap();
            assert_eq!(read, &carried);
            assert_eq!(read.stored().unwrap(), carried.stored().unwrap());
        }
        assert_eq!(
            std::str::from_utf8(&code.stored().unwrap()).unwrap(),
            r#"{"lines":[{"text":"a","change":"removed"},"b"],"diff":true}"#
        );
        for (kind, bytes, code, says) in [
            (
                "styled",
                &b"red,blue"[..],
                Code::BadContent,
                "not a styled text",
            ),
            (
                "styled",
                br#"{"spans": [{"text": "a", "size": 9}]}"#,
                Code::BadContent,
                "`spans[0].size`",
            ),
            ("code", br#"{"lines": []}"#, Code::BadContent, "no lines"),
            (
                "code",
                br#"{"lines": ["a"], "marks": [{"lines": [3, 1]}]}"#,
                Code::BadContent,
                "`marks[0]`",
            ),
        ] {
            let failure = content(kind, bytes.to_vec(), None).unwrap_err();
            assert_eq!(failure.code, code, "{kind}: {}", failure.message);
            assert!(
                failure.message.contains(says),
                "{kind}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_drawing_is_read_from_its_json_kept_as_the_canvas_keeps_it_and_refused_at_its_place() {
        let read = content(
            "draw",
            br#"{"view": [0, 0, 10, 10], "shapes": [{"circle": [5, 5, 2], "id": "dot", "fill": "blue"}]}"#.to_vec(),
            None,
        )
        .unwrap();
        let carried: Content = serde_json::from_value(json!({
            "kind": "draw", "view": [0, 0, 10, 10], "shapes": [{"id": "dot", "circle": [5, 5, 2], "fill": "blue"}]
        }))
        .unwrap();

        // Kept as a call that carries the same drawing keeps it, so that both sides name it by one hash.
        assert_eq!(read, carried);
        assert_eq!(read.stored().unwrap(), carried.stored().unwrap());
        for (bytes, code, says) in [
            (&b"[1, 2]"[..], Code::BadContent, "not a drawing"),
            (
                br#"{"view": [0, 0, 10, 10], "shapes": [{"group": [{"polygon": [[0, 0], [2, 2], [2, 0], [0, 2]]}]}]}"#,
                Code::BadContent,
                "`content.shapes[0].group[0].polygon`",
            ),
            (
                br#"{"view": [0, 0, 10, 10], "shapes": [{"circle": [5, 5, 2], "id": "a/b"}]}"#,
                Code::BadId,
                "`content.shapes[0].id`",
            ),
        ] {
            let failure = content("draw", bytes.to_vec(), None).unwrap_err();
            assert_eq!(failure.code, code, "{}", failure.message);
            assert!(failure.message.contains(says), "{}", failure.message);
        }
    }

    #[test]
    fn content_is_read_from_a_file_or_stdin_and_never_past_the_cap() {
        let dir = std::env::temp_dir().join(format!("scc-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, b"from the file").unwrap();
        let big = dir.join("big.txt");
        std::fs::write(&big, vec![b'x'; MAX_CONTENT_BYTES + 1]).unwrap();

        let from_file = read(file.to_str(), &Env::default());
        let from_stdin = read(None, &Env::default().with_input(&b"from stdin"[..]));
        let too_big = read(big.to_str(), &Env::default()).unwrap_err();
        let missing = read(dir.join("none.txt").to_str(), &Env::default()).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(from_file.unwrap(), b"from the file");
        assert_eq!(from_stdin.unwrap(), b"from stdin");
        assert_eq!(too_big.code, Code::TooLarge);
        assert_eq!(missing.code, Code::Io);
    }

    /// Whether no file holds a `kind`: a control's or a feed's, which only a document or a patch puts.
    fn in_no_file(kind: &str) -> bool {
        Control::KINDS.contains(&kind) || kind == "feed"
    }

    #[test]
    fn kinds_lists_every_kind_with_its_options() {
        let listed = kinds(&Described::NoCanvas, Asked::All).unwrap();
        let names: Vec<&str> = listed["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|kind| kind["kind"].as_str().unwrap())
            .collect();

        assert_eq!(names, Content::KINDS);
        // The command line reads every kind the protocol has from a file but the controls and the feed, and no
        // other: a scene from its JSON, which names its models' files.
        let own: Vec<&str> = KINDS.iter().map(|(kind, ..)| *kind).collect();
        let files: Vec<&str> = Content::KINDS
            .into_iter()
            .filter(|kind| !in_no_file(kind))
            .collect();
        assert_eq!(own, files);
        for kind in listed["kinds"].as_array().unwrap() {
            let in_none = in_no_file(kind["kind"].as_str().unwrap());
            assert!(kind["from"].is_string(), "{kind}");
            assert_eq!(kind["options"].is_array(), !in_none, "{kind}");
        }
        let feed = &listed["kinds"][9];
        assert_eq!(feed["kind"], "feed");
        assert_eq!(feed["from"], FEED_FROM);
        assert_eq!(
            listed["kinds"][2]["options"],
            json!(["--title", "--caption", "--alt"])
        );
        let scene = &listed["kinds"][8];
        assert_eq!(scene["kind"], "scene");
        assert_eq!(scene["from"], SCENE_FROM, "no --hash names a scene");
        assert_eq!(scene["options"], json!(["--title", "--caption"]));
    }

    #[test]
    fn kinds_lists_the_kinds_a_line_each_and_gives_one_kind_or_one_part_whole() {
        let index = kinds(&Described::NoCanvas, Asked::Index).unwrap();
        let all = kinds(&Described::NoCanvas, Asked::All).unwrap();
        let listed = index["kinds"].as_array().unwrap();
        let names: Vec<&str> = listed
            .iter()
            .map(|kind| kind["kind"].as_str().unwrap())
            .collect();
        assert_eq!(names, Content::KINDS);
        assert!(
            listed
                .iter()
                .all(|kind| kind.as_object().unwrap().len() == 2 && kind["shows"].is_string()),
            "a kind and what it shows, a line each"
        );
        assert_eq!(index["note"], all["note"], "said whatever is asked for");
        for part in index["parts"].as_array().unwrap() {
            let part = part.as_str().unwrap();
            let one = kinds(&Described::NoCanvas, Asked::One(part)).unwrap();
            assert_eq!(one[part], all[part], "{part}");
            assert!(one["about"].is_string(), "{part}");
        }
        let image = kinds(&Described::NoCanvas, Asked::One("image")).unwrap();
        assert_eq!(image["kind"], all["kinds"][2]);
        let unknown = kinds(&Described::NoCanvas, Asked::One("picture")).unwrap_err();
        assert_eq!(unknown.code, Code::BadArguments);
        assert!(unknown.message.contains("`picture`"), "{}", unknown.message);
        assert!(unknown.hint.contains("`canvas kinds`"), "{}", unknown.hint);
    }

    #[test]
    fn kinds_offers_a_content_by_its_hash_only_where_the_canvas_has_the_field() {
        let mut before = describe::description();
        for info in &mut before.kinds {
            info.fields.retain(|field| field.name != "hash");
        }
        let froms = |listed: &Value| -> Vec<String> {
            listed["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|kind| kind["from"].as_str().unwrap().to_owned())
                .collect()
        };

        let old = froms(&kinds(&Described::Canvas(Box::new(before)), Asked::All).unwrap());
        let own = froms(&kinds(&Described::NoCanvas, Asked::All).unwrap());

        assert_eq!(old.len(), Content::KINDS.len());
        assert!(old.iter().all(|from| !from.contains("--hash")), "{old:?}");
        assert!(
            own.iter().all(|from| from.ends_with(NAMED)
                || from == CONTROL_FROM
                || from == FEED_FROM
                || from == SCENE_FROM),
            "{own:?}"
        );
        assert_eq!(own.iter().filter(|from| *from == SCENE_FROM).count(), 1);
        assert_eq!(own.iter().filter(|from| *from == CONTROL_FROM).count(), 7);
    }

    #[test]
    fn a_feed_is_put_by_a_document_or_a_patch_and_no_file_or_hash_holds_one() {
        let env = Env::default();
        let from_file = load("feed", Some("/nowhere/at/all"), None, &env).unwrap_err();
        let by_hash = named("feed", "4a7d1ed414474e40c3b2a19f0e5d6c7b", None).unwrap_err();
        for failure in [from_file, by_hash] {
            assert_eq!(failure.code, Code::BadArguments);
            assert!(failure.message.contains("feed"), "{}", failure.message);
            assert!(
                failure.hint.contains("canvas board apply") && failure.hint.contains("canvas chat"),
                "{}",
                failure.hint
            );
        }
    }

    #[test]
    fn a_scene_is_read_from_its_json_and_no_hash_or_store_holds_one_and_a_model_is_no_items_kind() {
        let env = Env::default();
        // A scene's content is its fields: no file names one in its place, no hash, and the store keeps none.
        let from_file = load("scene", Some("/nowhere/at/all"), None, &env).unwrap_err();
        let by_hash = named("scene", "4a7d1ed414474e40c3b2a19f0e5d6c7b", None).unwrap_err();
        let kept = load_stored("scene", Some("/nowhere/at/all"), None, &env).unwrap_err();
        for failure in [from_file, by_hash, kept] {
            assert_eq!(failure.code, Code::BadArguments);
            assert!(failure.message.contains("scene"), "{}", failure.message);
            assert!(
                failure.hint.contains("--kind scene --file scene.json")
                    && failure.hint.contains("canvas content put --kind model"),
                "{}",
                failure.hint
            );
            assert!(!failure.hint.contains("content_put"), "{}", failure.hint);
        }
        let model = load("model", Some("/nowhere/at/all"), None, &env).unwrap_err();
        assert_eq!(model.code, Code::BadArguments);
        assert!(
            model.hint.contains("canvas show chair.glb"),
            "{}",
            model.hint
        );
    }

    #[test]
    fn a_model_is_kept_as_its_files_bytes_once_the_canvass_check_of_a_model_passes() {
        let dir = TestDir::new("content-model");
        let good = dir.join("triangle.glb");
        let draco = dir.join("draco.glb");
        std::fs::write(&good, triangle_glb(&[])).unwrap();
        std::fs::write(&draco, triangle_glb(&["KHR_draco_mesh_compression"])).unwrap();
        let env = Env::default();

        assert_eq!(
            load_stored(MODEL, good.to_str(), None, &env).unwrap(),
            triangle_glb(&[])
        );
        let from_stdin = Env::default().with_input(triangle_glb(&["KHR_materials_unlit"]));
        assert!(load_stored(MODEL, None, None, &from_stdin).is_ok());
        let refused = load_stored(MODEL, draco.to_str(), None, &env).unwrap_err();
        assert_eq!(
            refused,
            read_model(
                &triangle_glb(&["KHR_draco_mesh_compression"]),
                &mut no_files
            )
            .unwrap_err()
        );
        assert!(refused.message.contains("Draco"), "{refused:?}");
        let not_one = Env::default().with_input(&b"# notes"[..]);
        assert_eq!(
            load_stored(MODEL, None, None, &not_one).unwrap_err().code,
            Code::BadContent
        );
        assert_eq!(
            load_stored(MODEL, good.to_str(), Some("words"), &env)
                .unwrap_err()
                .code,
            Code::BadArguments
        );
    }

    #[test]
    fn grown_content_and_a_synths_patch_are_read_from_their_files_each_once_and_refused_at_their_place()
     {
        let dir = TestDir::new("content-grown");
        let tree = dir.join("tree.lsys");
        std::fs::write(&tree, "omega: F\nF -> F F").unwrap();
        let config = dir.join("brick.json");
        std::fs::write(&config, r#"{"$type": "Brick", "seed": 7}"#).unwrap();
        let broken = dir.join("broken.json");
        std::fs::write(&broken, "{not json").unwrap();
        let env = Env::default();
        let (tree, config, broken) = (
            tree.to_str().unwrap(),
            config.to_str().unwrap(),
            broken.to_str().unwrap(),
        );

        let mut scene = json!({"nodes": [
            {"plant": {"file": tree, "steps": 2}, "texture": {"file": config}},
            {"group": [{"plant": {"file": tree}}]}
        ]});
        inline_files(&mut scene, &env).unwrap();
        assert_eq!(
            scene,
            json!({"nodes": [
                {"plant": {"source": "omega: F\nF -> F F", "steps": 2}, "texture": {"config": {"$type": "Brick", "seed": 7}}},
                {"group": [{"plant": {"source": "omega: F\nF -> F F"}}]}
            ]})
        );
        let mut sound = json!({"kind": "sound", "synth": {"file": config, "note": 64}});
        inline_files(&mut sound, &env).unwrap();
        assert_eq!(sound["synth"]["patch"]["seed"], 7);

        for (mut content, at, says) in [
            (
                json!({"nodes": [{"building": {"file": tree, "rules": "Lot --> Extrude(3)"}}]}),
                "content.nodes[0].building",
                "gives both `file` and `rules`",
            ),
            (
                json!({"nodes": [{"avatar": {"file": 7}}]}),
                "content.nodes[0].avatar.file",
                "is a path, as a string",
            ),
            (
                json!({"synth": {"file": broken}}),
                "content.synth.file",
                "the file is not JSON",
            ),
            (
                json!({"nodes": [{"plant": {"file": dir.join("gone.lsys").to_str().unwrap()}}]}),
                "content.nodes[0].plant.file",
                "could not read",
            ),
        ] {
            let failure = inline_files(&mut content, &env).unwrap_err();
            assert!(
                failure.message.contains(&format!("`{at}")) && failure.message.contains(says),
                "{}",
                failure.message
            );
        }
        let mut many = json!({"nodes": vec![json!({"plant": {"file": tree}}); MOST_FILED + 1]});
        assert_eq!(
            inline_files(&mut many, &env).unwrap_err().code,
            Code::TooLarge
        );
    }

    #[test]
    fn a_scenes_nodes_name_their_models_by_file_which_are_read_and_named_by_their_hashes() {
        let dir = TestDir::new("content-scene");
        let triangle = dir.join("triangle.glb");
        std::fs::write(&triangle, triangle_glb(&[])).unwrap();
        let webp = dir.join("webp.glb");
        std::fs::write(&webp, triangle_glb(&["EXT_texture_webp"])).unwrap();
        let hash = ContentHash::of(&triangle_glb(&[]));
        let other = ContentHash::of(b"another model");
        let path = triangle.to_str().unwrap();
        let scene = dir.join("scene.json");
        std::fs::write(
            &scene,
            json!({"nodes": [{"file": path, "move": [1, 0, 0]}, {"model": other.as_str()},
                             {"group": [{"box": [1, 1, 1]}, {"file": path}], "move": [0, 1, 0]}],
                   "camera": {"yaw": 10}})
            .to_string(),
        )
        .unwrap();
        let env = Env::default();

        let (content, files) = load_scene(scene.to_str(), &env).unwrap();
        let carried: Content = serde_json::from_value(json!({"kind": "scene",
            "nodes": [{"model": hash.as_str(), "move": [1, 0, 0]}, {"model": other.as_str()},
                      {"group": [{"box": [1, 1, 1]}, {"model": hash.as_str()}], "move": [0, 1, 0]}],
            "camera": {"yaw": 10}}))
        .unwrap();
        assert_eq!(content, carried);
        let at: Vec<&str> = files.iter().map(|file| file.at.as_str()).collect();
        assert_eq!(
            at,
            ["content.nodes[0].file", "content.nodes[2].group[1].file"]
        );
        assert!(
            files
                .iter()
                .all(|file| file.hash == hash && file.path == path)
        );

        // Each fault at its node: both keys, a path that is no string, a file that is no model the canvas shows, and
        // one that is not there; and a scene that does not keep its rules or does not read.
        for (nodes, code, says) in [
            (
                json!([{"file": path, "model": other.as_str()}]),
                Code::BadDocument,
                "`content.nodes[0]` gives both `file` and `model`".to_owned(),
            ),
            (
                json!([{"model": other.as_str()}, {"file": 7}]),
                Code::BadDocument,
                "`content.nodes[1].file` is a path, as a string, not 7".to_owned(),
            ),
            (
                json!([{"group": [{"group": [{"file": path, "model": other.as_str()}]}]}]),
                Code::BadDocument,
                "`content.nodes[0].group[0].group[0]` gives both `file` and `model`".to_owned(),
            ),
            (
                json!([{"file": webp.to_str().unwrap()}]),
                Code::BadContent,
                format!(
                    "`content.nodes[0].file`, {}: the model requires `EXT_texture_webp`",
                    webp.display()
                ),
            ),
            (
                json!([{"file": dir.join("gone.glb").to_str().unwrap()}]),
                Code::Io,
                "`content.nodes[0].file`".to_owned(),
            ),
            (
                json!([{"model": other.as_str(), "move": [0, 2e6, 0]}]),
                Code::BadContent,
                "`content.nodes[0].move` holds 2000000".to_owned(),
            ),
            (
                json!([{"file": path, "colour": "red"}]),
                Code::BadContent,
                "the scene does not read: unknown field `colour`".to_owned(),
            ),
        ] {
            std::fs::write(&scene, json!({"nodes": nodes}).to_string()).unwrap();
            let failure = load_scene(scene.to_str(), &env).unwrap_err();
            assert_eq!(failure.code, code, "{says}: {failure:?}");
            assert!(failure.message.starts_with(&says), "{says}: {failure:?}");
        }
        // The scene is checked before any file is read: 1,001 nodes that name a missing file are too many nodes, and
        // a fault of a node after one is that node's. Each distinct path is read once, for every node that names it.
        let gone = dir.join("gone.glb");
        let gone = gone.to_str().unwrap();
        for (nodes, code, says) in [
            (
                json!(vec![json!({"file": gone}); 1001]),
                Code::TooLarge,
                "the scene holds 1001 nodes",
            ),
            (
                json!([{"file": gone}, {"box": [1, 1, 1], "range": 2}]),
                Code::BadContent,
                "`content.nodes[1].range` is given",
            ),
        ] {
            std::fs::write(&scene, json!({"nodes": nodes}).to_string()).unwrap();
            let failure = load_scene(scene.to_str(), &env).unwrap_err();
            assert_eq!(failure.code, code, "{says}: {failure:?}");
            assert!(failure.message.starts_with(says), "{says}: {failure:?}");
        }
        std::fs::write(
            &scene,
            json!({"nodes": vec![json!({"file": path}); 1000]}).to_string(),
        )
        .unwrap();
        let (_, files) = load_scene(scene.to_str(), &env).unwrap();
        assert_eq!(files.len(), 1000);
        assert!(files.iter().all(|file| file.hash == hash));
        let unread = load_scene(None, &Env::default().with_input(&b"[1, 2]"[..])).unwrap_err();
        assert!(
            unread
                .message
                .starts_with("the scene is not the JSON object of its fields")
        );
    }

    /// The triangle of [`triangle_glb`] as a glTF, its buffer named by `buffer`, with `images`, each named by its
    /// `uri`, and a texture of the first.
    fn triangle_gltf(buffer: &str, images: &[&str]) -> Value {
        let mut json = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                           "min": [0, 0, 0], "max": [1, 1, 0]}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36, "uri": buffer}]
        });
        if !images.is_empty() {
            json["images"] = images.iter().map(|uri| json!({"uri": uri})).collect();
            json["textures"] = json!([{"source": 0}]);
        }
        json
    }

    /// The triangle's buffer: three corners, each three floats.
    fn triangle_bin() -> Vec<u8> {
        [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|at| at.to_le_bytes())
            .collect()
    }

    /// The start of a PNG of `width` by `height` pixels: its signature and its header, as much as the canvas reads of a
    /// model's image as it is put.
    fn png_head(width: u32, height: u32) -> Vec<u8> {
        let mut file = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        file.extend_from_slice(&width.to_be_bytes());
        file.extend_from_slice(&height.to_be_bytes());
        file.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        file
    }

    #[test]
    fn a_gltf_with_its_files_beside_it_names_each_by_its_store_name_and_puts_each_once() {
        let dir = TestDir::new("content-beside");
        std::fs::create_dir_all(dir.join("textures")).unwrap();
        let (bin, png) = (triangle_bin(), png_head(4, 2));
        std::fs::write(dir.join("tri.bin"), &bin).unwrap();
        std::fs::write(dir.join("textures").join("wood grain.png"), &png).unwrap();
        // The image named twice, once percent-encoded and once by another path to the same file: read once a path,
        // and put once.
        let written = triangle_gltf(
            "tri.bin",
            &["textures/wood%20grain.png", "./textures/wood grain.png"],
        );
        let gltf = dir.join("tri.gltf");
        // Its members in an order of their own, `extras` first.
        let text = format!(
            "{{\"extras\": {{\"by\": \"hand\"}}, {}",
            &written.to_string()[1..]
        );
        std::fs::write(&gltf, &text).unwrap();
        let env = Env::default();

        let model = load_model(gltf.to_str(), &env).unwrap();
        let (bin_hash, png_hash) = (ContentHash::of(&bin), ContentHash::of(&png));
        let named: Value = serde_json::from_slice(&model.bytes).unwrap();
        let mut expected = written.clone();
        expected["extras"] = json!({"by": "hand"});
        expected["buffers"][0]["uri"] = json!(format!("{bin_hash}.bin"));
        expected["images"][0]["uri"] = json!(format!("{png_hash}.png"));
        expected["images"][1]["uri"] = json!(format!("{png_hash}.png"));
        assert_eq!(named, expected);
        // Its members stay in their order, each as its text but the lists of buffers and images.
        let rewritten = String::from_utf8(model.bytes.clone()).unwrap();
        assert!(
            rewritten.starts_with("{\"extras\":{\"by\": \"hand\"},\"accessors\":"),
            "{rewritten}"
        );
        assert_eq!(
            model.beside,
            [
                Beside {
                    hash: bin_hash.clone(),
                    path: dir.join("tri.bin").to_str().unwrap().to_owned(),
                },
                Beside {
                    hash: png_hash.clone(),
                    path: dir
                        .join("textures/wood grain.png")
                        .to_str()
                        .unwrap()
                        .to_owned(),
                },
            ]
        );
        // As the canvas reads it from its store, which holds the files.
        let facts = read_model(&model.bytes, &mut |hash: &ContentHash| {
            Ok([&bin, &png]
                .into_iter()
                .find(|bytes| ContentHash::of(bytes) == *hash)
                .cloned())
        })
        .unwrap();
        assert_eq!((facts.images, facts.pixels), (2, 2 * 8));
        assert_eq!(
            load_stored(MODEL, gltf.to_str(), None, &env).unwrap(),
            model.bytes
        );
        // A scene's node names it by its file, with the files beside it.
        let scene = dir.join("scene.json");
        std::fs::write(
            &scene,
            json!({"nodes": [{"file": gltf.to_str().unwrap()}]}).to_string(),
        )
        .unwrap();
        let (_, files) = load_scene(scene.to_str(), &env).unwrap();
        assert_eq!(files[0].hash, ContentHash::of(&model.bytes));
        assert_eq!(files[0].beside, model.beside);
        // A glTF whose buffer is a `data:` URI is its own bytes, and names no file.
        let inline = triangle_gltf(
            "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA",
            &[],
        );
        std::fs::write(&gltf, inline.to_string()).unwrap();
        let model = load_model(gltf.to_str(), &env).unwrap();
        assert_eq!(model.bytes, inline.to_string().into_bytes());
        assert!(model.beside.is_empty());
    }

    #[test]
    fn a_file_beside_a_gltf_out_of_its_folder_or_named_by_a_url_or_no_png_or_jpeg_is_refused_with_how_to_put_it()
     {
        let dir = TestDir::new("content-beside-refused");
        std::fs::create_dir_all(dir.join("model").join("sub")).unwrap();
        let bin = triangle_bin();
        for name in ["tri.bin", "model/tri.bin", "model/sub/tri.bin"] {
            std::fs::write(dir.join(name), &bin).unwrap();
        }
        let gltf = dir.join("model").join("tri.gltf");
        let env = Env::default();
        let refused = |json: &Value| {
            std::fs::write(&gltf, json.to_string()).unwrap();
            load_model(gltf.to_str(), &env).unwrap_err()
        };
        for (uri, why) in [
            (
                "../tri.bin",
                "a path that leaves the model's folder by `..`",
            ),
            (
                "sub/../../tri.bin",
                "a path that leaves the model's folder by `..`",
            ),
            (
                "%2E%2E/tri.bin",
                "a path that leaves the model's folder by `..`",
            ),
            (
                dir.join("tri.bin").to_str().unwrap(),
                "an absolute path, and the command line reads a model's files from its folder",
            ),
            ("%2Ftmp%2Ftri.bin", "an absolute path"),
            (
                "https://example.com/tri.bin",
                "a URL, and the command line never fetches one",
            ),
            ("file:tri.bin", "a URL"),
            ("C:/model/tri.bin", "a URL"),
            ("sub\\tri.bin", "a path with a backslash"),
            ("sub%5Ctri.bin", "a path with a backslash"),
            ("", "an empty path"),
            (
                "tri%2.bin",
                "whose `%` is not followed by two hexadecimal digits",
            ),
            ("tri%ff.bin", "whose `%` escapes do not decode to UTF-8"),
        ] {
            let failure = refused(&triangle_gltf(uri, &[]));
            assert_eq!(failure.code, Code::BadContent, "{uri}: {failure:?}");
            assert!(
                failure
                    .message
                    .starts_with(&format!("the model's `buffers[0]` names `{uri}`, {why}")),
                "{uri}: {failure:?}"
            );
            assert!(
                failure.hint.starts_with("copy the file beside the model")
                    && failure.hint.contains("gltf-transform copy"),
                "{uri}: {failure:?}"
            );
        }
        // Inside its folder and its subfolders, it reads.
        for uri in [
            "tri.bin",
            "./tri.bin",
            "sub/tri.bin",
            "sub/./tri.bin",
            "sub%2Ftri.bin",
        ] {
            assert!(
                load_model(
                    {
                        std::fs::write(&gltf, triangle_gltf(uri, &[]).to_string()).unwrap();
                        gltf.to_str()
                    },
                    &env
                )
                .is_ok(),
                "{uri}"
            );
        }
        // A file that is not there, or is no file, is told at its place; an image that is no PNG or JPEG is refused
        // before its name is written.
        let gone = refused(&triangle_gltf("gone.bin", &[]));
        assert_eq!(gone.code, Code::Io, "{gone:?}");
        assert!(
            gone.message.starts_with("the model's `buffers[0]` names "),
            "{gone:?}"
        );
        let folder = refused(&triangle_gltf("sub", &[]));
        assert!(
            folder.message.ends_with("is not a file on disk"),
            "{folder:?}"
        );
        std::fs::write(dir.join("model").join("wood.webp"), b"RIFF\0\0\0\0WEBPVP8 ").unwrap();
        let webp = refused(&triangle_gltf("tri.bin", &["wood.webp"]));
        assert_eq!(
            (webp.code, webp.message.as_str()),
            (
                Code::BadContent,
                "the model's `images[0]` names `wood.webp`, which is neither a PNG nor a JPEG, and the canvas shows \
                 a model's images in PNG or JPEG"
            )
        );
        // A file shorter than its buffer says is the model's check's to refuse, as the canvas would.
        std::fs::write(dir.join("model").join("short.bin"), &bin[..20]).unwrap();
        let short = refused(&triangle_gltf("short.bin", &[]));
        assert!(
            short
                .message
                .ends_with("says 36 bytes, and its file holds 20"),
            "{short:?}"
        );
        // A glTF from stdin has no folder to find its files in.
        let piped =
            Env::default().with_input(triangle_gltf("tri.bin", &[]).to_string().into_bytes());
        let failure = load_model(None, &piped).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure
                .message
                .starts_with("the glTF from stdin names files beside it"),
            "{failure:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_beside_a_gltf_that_leads_out_of_its_folder_is_refused_and_one_that_stays_inside_reads()
     {
        use std::os::unix::fs::symlink;
        let dir = TestDir::new("content-beside-links");
        std::fs::create_dir_all(dir.join("model").join("sub")).unwrap();
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        let bin = triangle_bin();
        for name in ["elsewhere/tri.bin", "model/sub/tri.bin"] {
            std::fs::write(dir.join(name), &bin).unwrap();
        }
        // A link to a file out of the folder, a link to a folder out of it, and links that stay inside it.
        let model = dir.join("model");
        symlink(dir.join("elsewhere").join("tri.bin"), model.join("out.bin")).unwrap();
        symlink(dir.join("elsewhere"), model.join("outside")).unwrap();
        symlink(model.join("sub").join("tri.bin"), model.join("in.bin")).unwrap();
        symlink("sub", model.join("inside")).unwrap();
        let gltf = model.join("tri.gltf");
        let env = Env::default();
        let load = |uri: &str| {
            std::fs::write(&gltf, triangle_gltf(uri, &[]).to_string()).unwrap();
            load_model(gltf.to_str(), &env)
        };
        let real = std::fs::canonicalize(dir.join("elsewhere").join("tri.bin")).unwrap();
        for uri in ["out.bin", "outside/tri.bin"] {
            let failure = load(uri).unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{uri}: {failure:?}");
            assert_eq!(
                failure.message,
                format!(
                    "the model's `buffers[0]` names `{uri}`, a path that leads out of the model's folder through a \
                     link, to {}, and the command line reads a model's files from its folder and its subfolders alone",
                    real.display()
                ),
                "{uri}"
            );
            assert!(
                failure.hint.starts_with("copy the file beside the model")
                    && failure.hint.contains("gltf-transform copy"),
                "{uri}: {failure:?}"
            );
        }
        for uri in ["in.bin", "inside/tri.bin"] {
            let read = load(uri).unwrap();
            assert_eq!(read.beside[0].hash, ContentHash::of(&bin), "{uri}");
        }
        // The glTF itself reached through a link to its folder: the folder's real path is the one its files are under.
        symlink(&model, dir.join("linked")).unwrap();
        let through = dir.join("linked").join("tri.gltf");
        std::fs::write(&gltf, triangle_gltf("inside/tri.bin", &[]).to_string()).unwrap();
        assert!(load_model(through.to_str(), &env).is_ok());
        std::fs::write(&gltf, triangle_gltf("outside/tri.bin", &[]).to_string()).unwrap();
        assert_eq!(
            load_model(through.to_str(), &env).unwrap_err().code,
            Code::BadContent
        );
    }

    #[test]
    fn a_control_is_put_by_a_document_or_a_patch_and_no_file_or_hash_holds_one() {
        let env = Env::default();
        for kind in Control::KINDS {
            let from_file = load(kind, Some("/nowhere/at/all"), None, &env).unwrap_err();
            let by_hash = named(kind, "4a7d1ed414474e40c3b2a19f0e5d6c7b", None).unwrap_err();
            for failure in [from_file, by_hash] {
                assert_eq!(failure.code, Code::BadArguments, "{kind}");
                assert!(failure.message.contains("control"), "{}", failure.message);
                assert!(
                    failure.hint.contains("canvas board apply"),
                    "{}",
                    failure.hint
                );
            }
        }
    }
}
