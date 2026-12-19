//! Items on the canvas's side: what a put keeps of an item ([`keep`]), of a document's items ([`keep_document`]) and
//! of the items a patch puts ([`keep_patch`]), and how an image is read, for a put and for showing it ([`decode`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Cursor};
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};

use image::{DynamicImage, ImageReader, Limits};
use symbios_canvas_protocol::scene::MAX_BOARD_DECODED;
use symbios_canvas_protocol::sound::SoundSource;
use symbios_canvas_protocol::span::missing_link;
use symbios_canvas_protocol::track::{self, Listed, Track, Transition};
use symbios_canvas_protocol::{
    Change, Clocks, Code, Content, ContentHash, Failure, HeldContent, HeldItem, Id, ImageFormat,
    Item, Keys, Kind, MAX_BOARD_ITEMS, MAX_CONTENT_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE,
    MAX_PARTED_BYTES, ModelFacts, Node, Problem, State, When, action_problems, board_costs_past,
    board_decoded_failure, board_expression_problem, board_marks_problem, board_scenes_problem,
    clock_problems, clock_use_problems, control_problems, document_problems, doing_problems,
    live_problems, page_problems, read_code, read_draw, read_model, read_sound, read_styled,
    read_table, sound_use_problems, span_links, state_problems, track_problems,
};

use crate::sound::check_decodes;
use crate::store::Keeps;

/// How many images the canvas decodes at once, for puts and for the window together. An image can take hundreds of
/// mebibytes while it unpacks, and nothing else bounds how many puts arrive at once.
const DECODES_AT_ONCE: usize = 2;

/// How many images are being decoded, and the signal that one is done.
static DECODING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// What a decode found of an image: its format, its width and its height.
type ImageFacts = (ImageFormat, u32, u32);

/// How many images' facts the canvas remembers at most; past that it forgets them all, and finds each again.
const FACTS_KEPT: usize = 4096;

/// What decoding found of each image the canvas decoded for a put, by its content's hash. The bytes under a hash
/// never change, so an image an item names again, as every `board_apply` of a board that shows it does, is read and
/// checked against its hash, but not decoded again.
static IMAGE_FACTS: LazyLock<Mutex<HashMap<ContentHash, ImageFacts>>> =
    LazyLock::new(Default::default);

/// A turn to decode an image, given back when dropped.
struct Turn;

impl Turn {
    /// Waits for a turn.
    fn take() -> Self {
        let (busy, done) = &DECODING;
        let mut busy = done
            .wait_while(
                busy.lock().unwrap_or_else(PoisonError::into_inner),
                |busy| *busy >= DECODES_AT_ONCE,
            )
            .unwrap_or_else(PoisonError::into_inner);
        *busy += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (busy, done) = &DECODING;
        *busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        done.notify_one();
    }
}

/// What reading contents back from the store found for the items of one call, by kind and hash, so that a call that
/// names one content for many items reads it and checks it once: a 16 MiB text that a thousand items name is read
/// once, not a thousand times. A content the store lacked is looked for again, as an item after it may carry it. A
/// styled text comes with the place of the first span that names each of its links, for the check of its item's
/// `links` ([`Found`]). The models it read, with the bytes they take together as the loader reads them, each distinct
/// model once, which bound what the call reads ([`ReadBack::model`]).
#[derive(Default)]
struct ReadBack(
    HashMap<(Kind, ContentHash), Result<Found, Failure>>,
    HashMap<ContentHash, Result<ModelFacts, Failure>>,
    u64,
);

/// A content read back from the store, as the board will hold it, and for a styled text each link its spans name, with
/// the index of the first span that names it, sorted by name.
#[derive(Clone)]
struct Found {
    content: HeldContent,
    links: Vec<(String, usize)>,
}

impl ReadBack {
    /// The content under `hash` as the board will hold it as `kind`, with the words `alt` for an image, read back
    /// from the store the first time the call asks for it ([`from_store`]); and, for a styled text, each link its
    /// spans name with the index of the first span that names it.
    fn content(
        &mut self,
        store: &dyn Keeps,
        kind: Kind,
        hash: &ContentHash,
        alt: Option<&str>,
    ) -> Result<Found, Failure> {
        let key = (kind, hash.clone());
        let found = if let Some(found) = self.0.get(&key) {
            found.clone()
        } else {
            let found = from_store(store, kind, hash);
            if !matches!(&found, Err(failure) if failure.code == Code::NoSuchContent) {
                self.0.insert(key, found.clone());
            }
            found
        };
        let mut found = found?;
        if let HeldContent::Image { alt: words, .. } = &mut found.content {
            *words = alt.map(str::to_owned);
        }
        Ok(found)
    }

    /// The facts of the model under `hash`, read back from the store and read as a model the first time the call asks
    /// for it ([`read_model`]), the files its glTF names by their store names read from the store too, one at a time
    /// ([`model_file`]); one the store lacked is looked for again, as a content is. Once the distinct models the call
    /// has read take more together than a board's take ([`MAX_BOARD_DECODED`]), the model that passes them and every
    /// model the call has not read yet are refused as a board past it is ([`board_decoded_failure`]), and no more
    /// is read: a board that holds the call's models would be refused anyway, and each model costs up to
    /// [`MAX_MODEL_DECODED`](symbios_canvas_protocol::scene::MAX_MODEL_DECODED) of reading and hashing its files,
    /// which a call of many models would multiply. A model's file, and each file it names, is checked to hold at most
    /// [`MAX_PARTED_BYTES`] before it is read.
    fn model(&mut self, store: &dyn Keeps, hash: &ContentHash) -> Result<ModelFacts, Failure> {
        if let Some(found) = self.1.get(hash) {
            return found.clone();
        }
        if self.2 > MAX_BOARD_DECODED {
            return Err(board_decoded_failure(self.2));
        }
        // A model's file is a content put in parts (canvas #60), and its length is checked before it is read.
        let found = within(store, hash, MAX_PARTED_BYTES, "the model", MODEL_HINT)
            .and_then(|()| {
                store
                    .get(hash.as_str())
                    .map_err(|error| not_in_store(hash, &error))
            })
            .and_then(|bytes| {
                read_model(&bytes, &mut |file: &ContentHash| model_file(store, file))
            });
        if !matches!(&found, Err(failure) if failure.code == Code::NoSuchContent) {
            self.1.insert(hash.clone(), found.clone());
        }
        if let Ok(facts) = &found {
            self.2 = self.2.saturating_add(facts.decoded);
            if self.2 > MAX_BOARD_DECODED {
                return Err(board_decoded_failure(self.2));
            }
        }
        found
    }
}

/// The hint of a model past the cap of a content put in parts.
const MODEL_HINT: &str = "decimate it, or scale its textures down, until its file keeps to the cap";

/// The file of the store `hash` that a model names by its store name, for [`read_model`]: none when the store lacks it
/// or holds only a spoiled copy, so that the model is refused with what to put first; a file the store cannot read is
/// [`Code::Io`], and one past [`MAX_PARTED_BYTES`], the most a content put in parts holds, is refused before it is
/// read.
fn model_file(store: &dyn Keeps, hash: &ContentHash) -> Result<Option<Vec<u8>>, Failure> {
    match store.size(hash.as_str()) {
        Ok(size) if size > MAX_PARTED_BYTES => {
            return Err(past_cap(
                "the model's file",
                hash,
                size,
                MAX_PARTED_BYTES,
                MODEL_HINT,
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(not_in_store(hash, &error)),
    }
    match store.get(hash.as_str()) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(not_in_store(hash, &error)),
    }
}

/// Keeps an item's content in `store`, the store itself or the batch of the item's call, whose contents are in the
/// store once it has settled ([`Keeps`]), and answers the item as the board will hold it. A content the item names
/// by its hash, the store holds already: it is read back and checked as its kind ([`from_store`]). A control holds no
/// content: the board holds it as it was put, once it is checked
/// ([`Control::check`](symbios_canvas_protocol::Control::check)).
pub fn keep(store: &dyn Keeps, item: &Item) -> Result<HeldItem, Failure> {
    keep_reading(store, item, &mut ReadBack::default())
}

/// Keeps an item's content as [`keep`] does, a content named by its hash read back once for all the items of the
/// call that name it ([`ReadBack`]). Its words are checked first, then its content, then its `do`, then its `links`
/// with the links a styled text's spans name, then its `live`, as the command line checks them, so that an item with
/// more than one fault is refused with the same one on both sides. A styled text named by its hash is checked against
/// its item's `links` as it is read back, at the first span that names a link the item lacks.
fn keep_reading(store: &dyn Keeps, item: &Item, read: &mut ReadBack) -> Result<HeldItem, Failure> {
    item.check_labels()?;
    let (content, named) = match &item.content {
        Content::Stored { kind, hash, alt } => {
            let found = read.content(store, *kind, hash, alt.as_deref())?;
            (found.content, found.links)
        }
        Content::Control(control) => {
            control.check()?;
            (HeldContent::Control(control.clone()), Vec::new())
        }
        // A sound's file is read back and checked once for the call, as a content named by its hash is, and the item's
        // own fields go beside its facts; a tone is held as it was put (canvas #30), and a synth's note once its patch
        // reads (canvas #65).
        Content::Sound(sound) => {
            sound.check()?;
            let (label, looped, volume) = (sound.label.clone(), sound.looped, sound.volume);
            let content = match &sound.source {
                SoundSource::Stored(hash) => {
                    let found = read.content(store, Kind::Sound, hash, None)?;
                    let HeldContent::Sound {
                        hash,
                        size,
                        format,
                        secs,
                        rate,
                        channels,
                        ..
                    } = found.content
                    else {
                        return Err(Failure::new(
                            Code::Internal,
                            "a sound read back from the store is held as another kind",
                            "this is a bug in the canvas: report it with the command",
                        ));
                    };
                    HeldContent::Sound {
                        hash,
                        size,
                        format,
                        tone: None,
                        synth: None,
                        secs,
                        rate,
                        channels,
                        label,
                        looped,
                        volume,
                    }
                }
                SoundSource::Tone(tone) => HeldContent::Sound {
                    hash: None,
                    size: None,
                    format: None,
                    tone: Some(*tone),
                    synth: None,
                    secs: tone.secs(),
                    rate: None,
                    channels: None,
                    label,
                    looped,
                    volume,
                },
                // A synth's patch is read by its engine, where this build has it, and its length is its note's at
                // its fields' defaults, as a name reads as the item is put (canvas #65).
                SoundSource::Synth(synth) => {
                    crate::grown::synth::check(synth)?;
                    HeldContent::Sound {
                        hash: None,
                        size: None,
                        format: None,
                        tone: None,
                        synth: Some(synth.clone()),
                        secs: synth.at(&|_| None).length(),
                        rate: None,
                        channels: None,
                        label,
                        looped,
                        volume,
                    }
                }
            };
            (content, Vec::new())
        }
        // A scene is held as it was put, with the facts of each model it shows, each read back from the store and read
        // as a model once for the call, and the bounds of what its nodes show together, every number of them finite,
        // and its models' entities together within their cap (canvas #22). Its grown nodes and its textures are read
        // by their engines first, where this build has them, and each grown node's bounds at rest join the scene's
        // (M6), as a model's do.
        Content::Scene(scene) => {
            scene.check()?;
            let grown = crate::grown::check_scene(scene)?;
            let mut models = BTreeMap::new();
            for hash in scene.models() {
                models.insert(hash.to_string(), read.model(store, hash)?);
            }
            let bounds = scene.check_models_with(&models, &|node| {
                grown
                    .iter()
                    .find(|(found, _)| std::ptr::eq(*found, node))
                    .map(|(_, bounds)| *bounds)
            })?;
            (
                HeldContent::Scene {
                    nodes: scene.nodes.clone(),
                    camera: scene.camera.clone().map(Box::new),
                    orbit: scene.orbit,
                    size: scene.size,
                    background: scene.background.clone(),
                    ground: scene.ground.clone().map(Box::new),
                    ambient: scene.ambient,
                    tonemapping: scene.tonemapping,
                    models,
                    bounds,
                },
                Vec::new(),
            )
        }
        // A feed holds no content: its entries are kept beside the board (canvas #45), and it is held as it was put.
        Content::Feed(feed) => (
            HeldContent::Feed {
                chat: feed.chat,
                entries: None,
            },
            Vec::new(),
        ),
        carried => (keep_carried(store, carried)?, Vec::new()),
    };
    item.check_do()?;
    // A carried styled text's spans are checked against the links here too ([`Item::check_links`]); one named by its
    // hash, against the links its spans name as it was read: the first span that names a missing link, as inline.
    item.check_links()?;
    if let Some((name, index)) = named
        .iter()
        .filter(|(name, _)| !item.links.has(name))
        .min_by_key(|(_, index)| *index)
    {
        return Err(missing_link(&format!("content.spans[{index}].link"), name));
    }
    item.check_live()?;
    item.check_marks()?;
    Ok(HeldItem {
        id: item.id.clone(),
        title: item.title.clone(),
        caption: item.caption.clone(),
        mark: item.mark,
        marks: item.marks.clone(),
        content,
        actions: item.actions.clone(),
        links: item.links.clone(),
        live: item.live.clone(),
    })
}

/// Checks a document, as `board_apply` carries it, as a board takes it, and keeps each item's content in the store
/// as [`keep`] does: its items as the board will hold them, in its order; or every problem found, each with its
/// place ([`Failure::document`]), as [`document_problems`] finds them, each item checked as [`keep`] checks it, then
/// as [`state_problems`] finds them in its state, then as [`control_problems`] finds them in the values its controls
/// show, as [`page_problems`] finds them in the values its layout's pages turn on, as [`doing_problems`] finds them
/// in its keys and whens, as [`action_problems`] finds them in the values its actions and whens name, as
/// [`live_problems`] finds them in the expressions of its items' and its layout's live properties (its clocks checked
/// before them, as [`clock_problems`] finds their problems, and after them as [`clock_use_problems`] finds the clocks
/// the board names that it does not declare), as [`board_scenes_problem`] finds its scenes past their cap, as
/// [`board_costs_past`] finds what its scenes cost together past their caps, as
/// [`board_marks_problem`] finds its images' marks past their cap together, and last as [`board_expression_problem`]
/// finds its expressions past their cap together. A failure that is the canvas's rather than the document's, a store
/// that is full or a disk that fails, ends the check: no item after it is kept, and the call fails with it.
pub fn keep_document(
    store: &dyn Keeps,
    title: Option<&str>,
    items: &[Item],
    layout: Option<&Node>,
    state: &State,
    (keys, when, clocks): (&Keys, &[When], &Clocks),
    (tracks, transitions): (&[Track], &[Transition]),
) -> Result<Vec<HeldItem>, Failure> {
    let mut held = Vec::with_capacity(items.len().min(MAX_BOARD_ITEMS));
    // Where each item kept is among the document's items, for the checks of its controls.
    let mut held_at = Vec::with_capacity(held.capacity());
    let mut ended = None;
    let mut read = ReadBack::default();
    let mut problems = document_problems(
        title,
        items,
        |item| Some(item.id.clone()),
        layout,
        |index, item| {
            if ended.is_some() {
                return None;
            }
            match keep_reading(store, item, &mut read) {
                Ok(kept) => {
                    held.push(kept);
                    held_at.push(index);
                    None
                }
                Err(failure) if canvas_failed(&failure) => {
                    ended = Some(failure);
                    None
                }
                Err(failure) => Some(failure),
            }
        },
    );
    if let Some(failure) = ended {
        return Err(failure);
    }
    problems.extend(state_problems(
        state.iter().map(|(name, start)| (name.as_str(), Ok(start))),
    ));
    let declared =
        |name: &symbios_canvas_protocol::Id| state.get(name).map(|start| Some(start.type_of()));
    problems.extend(control_problems(
        held_at.iter().map(|index| (*index, &items[*index])),
        declared,
    ));
    if let Some(layout) = layout {
        problems.extend(page_problems(layout, declared));
    }
    problems.extend(doing_problems(keys, when));
    problems.extend(action_problems(
        held_at.iter().map(|index| {
            let item = &items[*index];
            (*index, &item.id, item.actions.as_slice(), item.lists())
        }),
        keys,
        when,
        declared,
    ));
    problems.extend(clock_problems(clocks, declared));
    problems.extend(live_problems(
        held_at
            .iter()
            .map(|index| (*index, &items[*index].id, &items[*index].live)),
        layout,
        declared,
    ));
    problems.extend(clock_use_problems(
        held_at.iter().map(|index| {
            let item = &items[*index];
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
        layout,
        keys,
        when,
        clocks,
    ));
    // The sound items the document puts, whether or not each keeps its own rules, so that one with a problem of its own
    // is not told again as the problem of what names it.
    let sounds: HashSet<&Id> = items
        .iter()
        .filter(|item| matches!(item.content, Content::Sound(_)))
        .map(|item| &item.id)
        .collect();
    problems.extend(sound_use_problems(
        held_at.iter().map(|index| {
            let item = &items[*index];
            (
                *index,
                &item.id,
                item.actions.as_slice(),
                item.lists(),
                &item.live,
            )
        }),
        |id| sounds.contains(id),
        layout,
        keys,
        when,
        clocks,
    ));
    problems.extend(motion_problems(
        store,
        (tracks, transitions),
        clocks,
        (items, &held, &held_at),
        layout,
    ));
    problems.extend(board_scenes_problem(held_at.iter().map(|index| {
        let item = &items[*index];
        (*index, &item.id, matches!(item.content, Content::Scene(_)))
    })));
    problems.extend(
        board_costs_past(held.iter().zip(&held_at).filter_map(
            |(kept, index)| match &kept.content {
                HeldContent::Scene { nodes, models, .. } => {
                    Some((*index, nodes.as_slice(), models))
                }
                _ => None,
            },
        ))
        .map(|(index, failure)| {
            Problem::new(format!("items[{index}]"), Some(&items[index].id), failure)
        }),
    );
    problems.extend(board_marks_problem(held_at.iter().map(|index| {
        (*index, &items[*index].id, items[*index].marks.as_slice())
    })));
    problems.extend(board_expression_problem(
        held_at.iter().map(|index| {
            let item = &items[*index];
            (
                *index,
                &item.id,
                item.actions.as_slice(),
                item.lists(),
                &item.live,
            )
        }),
        layout,
        keys,
        when,
        clocks,
    ));
    if problems.is_empty() {
        Ok(held)
    } else {
        Err(Failure::document(problems))
    }
}

/// The problems of a document's tracks and transitions (canvas #50), as [`track_problems`] finds them, against the
/// items it keeps, `held`, each from the document's `items` at its index in `held_at`, its layout and its clocks. The
/// shapes a track names are looked for in its item's drawing, read back from the store, where it was kept: once for
/// each drawing a track names a shape of, and only then. A drawing that does not read back says nothing of its
/// shapes, and the store's own failure is told when the board draws it.
fn motion_problems(
    store: &dyn Keeps,
    (tracks, transitions): (&[Track], &[Transition]),
    clocks: &Clocks,
    (items, held, held_at): (&[Item], &[HeldItem], &[usize]),
    layout: Option<&Node>,
) -> Vec<Problem> {
    if tracks.is_empty() && transitions.is_empty() {
        return Vec::new();
    }
    let named: HashSet<&Id> = tracks
        .iter()
        .filter(|track| track.shape.is_some())
        .filter_map(|track| track.item.as_ref())
        .collect();
    let shapes: HashMap<&Id, HashMap<Id, bool>> = held
        .iter()
        .filter(|item| named.contains(&item.id))
        .filter_map(|item| {
            let HeldContent::Draw { hash, .. } = &item.content else {
                return None;
            };
            let drawing = read_draw(&store.get(hash).ok()?).ok()?;
            Some((&item.id, drawing.shape_ids()))
        })
        .collect();
    let by_id: HashMap<&Id, &HeldItem> = held.iter().map(|item| (&item.id, item)).collect();
    let given: HashSet<&Id> = items.iter().map(|item| &item.id).collect();
    debug_assert_eq!(held.len(), held_at.len());
    track_problems(
        Listed::all(tracks),
        Listed::all(transitions),
        clocks,
        |id| match by_id.get(id) {
            Some(item) => track::Found::Item {
                kind: item.content.kind(),
                live: &item.live,
                shapes: shapes.get(id),
                scene: item.scene_of(),
            },
            None if given.contains(id) => track::Found::Unread,
            None => track::Found::Missing,
        },
        layout,
    )
}

/// Keeps each item a patch puts as [`keep`] does, in the patch's order: for a put, its item as the board will hold
/// it, or the problem the item has, which the board tells at the change with the problems it finds itself
/// ([`crate::boards::Boards::patch_marked`]); nothing for any other change. A failure that is the canvas's rather than the
/// item's, a store that is full or a disk that fails, ends it, and the call fails with it.
pub fn keep_patch(
    store: &dyn Keeps,
    changes: &[Change],
) -> Result<Vec<Result<Option<HeldItem>, Failure>>, Failure> {
    let mut read = ReadBack::default();
    changes
        .iter()
        .map(|change| match change {
            Change::Put(item) => match keep_reading(store, item, &mut read) {
                Ok(held) => Ok(Ok(Some(held))),
                Err(failure) if canvas_failed(&failure) => Err(failure),
                Err(problem) => Ok(Err(problem)),
            },
            _ => Ok(Ok(None)),
        })
        .collect()
}

/// Whether a put's failure is the canvas's own rather than the content's: a store with no room, a disk that
/// cannot be read or written, a bug.
fn canvas_failed(failure: &Failure) -> bool {
    matches!(failure.code, Code::StoreFull | Code::Io | Code::Internal)
}

/// Keeps a content an item carries in `store`, checked first, and describes it as the board holds it. An image is
/// decoded whole first, so that one the canvas could not show is refused now, and takes no room in the store, rather
/// than shown broken later.
fn keep_carried(store: &dyn Keeps, content: &Content) -> Result<HeldContent, Failure> {
    let stored = content.stored()?;
    let size = count(stored.len());
    Ok(match content {
        Content::Text { .. } => HeldContent::Text {
            hash: store.put(&stored)?.into(),
            size,
        },
        Content::Markdown { .. } => HeldContent::Markdown {
            hash: store.put(&stored)?.into(),
            size,
        },
        Content::Image { image, alt } => {
            let (format, width, height) =
                dimensions_of(&ContentHash::of(image.as_slice()), image.as_slice())?;
            HeldContent::Image {
                hash: store.put(&stored)?.into(),
                format,
                size,
                width,
                height,
                alt: alt.clone(),
            }
        }
        Content::Table { columns, rows } => HeldContent::Table {
            hash: store.put(&stored)?.into(),
            size,
            columns: columns.clone(),
            rows: count(rows.len()),
        },
        Content::Styled { spans } => HeldContent::Styled {
            hash: store.put(&stored)?.into(),
            size,
            spans: count(spans.len()),
            links: span_links(spans),
        },
        Content::Code(view) => HeldContent::Code {
            hash: store.put(&stored)?.into(),
            size,
            lines: count(view.lines.len()),
            diff: view.diff,
        },
        Content::Draw(drawing) => HeldContent::Draw {
            hash: store.put(&stored)?.into(),
            size,
            shapes: count(drawing.count()),
            view: drawing.view,
            drawn: drawing.size,
        },
        // None comes here: `keep` holds a control as it was put, and `stored` above refuses one.
        Content::Control(control) => {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "a {} came to be kept as a content an item carries, and a control holds none",
                    control.kind()
                ),
                "this is a bug in the canvas: report it with the command",
            ));
        }
        // None comes here: `keep` reads a sound's file from the store, holds a tone as it was put, and `stored` above
        // refuses either.
        Content::Sound(_) => {
            return Err(Failure::new(
                Code::Internal,
                "a sound came to be kept as a content an item carries, and a sound carries none",
                "this is a bug in the canvas: report it with the command",
            ));
        }
        // None comes here: `keep` holds a scene as it was put, and `stored` above refuses one.
        Content::Scene(_) => {
            return Err(Failure::new(
                Code::Internal,
                "a scene came to be kept as a content an item carries, and a scene carries none",
                "this is a bug in the canvas: report it with the command",
            ));
        }
        // None comes here: `keep` holds a feed as it was put, and `stored` above refuses one.
        Content::Feed(_) => {
            return Err(Failure::new(
                Code::Internal,
                "a feed came to be kept as a content an item carries, and a feed holds none",
                "this is a bug in the canvas: report it with the command",
            ));
        }
        // None comes here: `keep` reads a content named by its hash from the store, and `stored` above refuses one.
        Content::Stored { hash, .. } => {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "the content `{hash}`, named by its hash, came to be kept as one an item carries"
                ),
                "this is a bug in the canvas: report it with the command",
            ));
        }
    })
}

/// Describes a content the store holds, named by its hash, as the board will hold it as `kind`, once its bytes are
/// read back and checked as a put of the kind checks them: a text's UTF-8, an image decoded whole, a table, a styled
/// text, a code view or a drawing read with its caps and checked. An image has no words yet: they are the item's
/// ([`ReadBack::content`]). Nothing is written: a put keeps nothing it has not checked, but `content_put` keeps bytes
/// of any kind, and only the item says what they are.
fn from_store(store: &dyn Keeps, kind: Kind, hash: &ContentHash) -> Result<Found, Failure> {
    // Its length first, from the disk, within the most its kind may hold (canvas #60), so that a content far past it,
    // such as a model of 256 MiB named as a text, is never read.
    let hint = if kind.most_bytes() > MAX_CONTENT_BYTES as u64 {
        "show less at once: scale an image down, or shorten a sound"
    } else {
        "show less at once: split a text or a table over several items"
    };
    within(store, hash, kind.most_bytes(), "the content", hint)?;
    let bytes = store
        .get(hash.as_str())
        .map_err(|error| not_in_store(hash, &error))?;
    let size = count(bytes.len());
    let hash_text = hash.to_string();
    let content = match kind {
        // None comes here: a control has no `hash` to name a content by, as it holds none.
        Kind::Button
        | Kind::Toggle
        | Kind::Choice
        | Kind::Slider
        | Kind::Number
        | Kind::Field
        | Kind::Transport
        | Kind::Feed
        | Kind::Scene => {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "a {} came to be read from the store, and a control, a feed or a scene holds no content",
                    kind.name()
                ),
                "this is a bug in the canvas: report it with the command",
            ));
        }
        Kind::Text | Kind::Markdown => {
            if let Err(error) = std::str::from_utf8(&bytes) {
                return Err(Failure::new(
                    Code::BadContent,
                    format!(
                        "the content `{hash}` is not UTF-8, and a {} is UTF-8 text: {error}",
                        kind.name()
                    ),
                    "name it as the kind it is, or put the text as UTF-8 with `canvas content put`",
                ));
            }
            if kind == Kind::Text {
                HeldContent::Text {
                    hash: hash_text,
                    size,
                }
            } else {
                HeldContent::Markdown {
                    hash: hash_text,
                    size,
                }
            }
        }
        Kind::Image => {
            let (format, width, height) = dimensions_of(hash, &bytes)?;
            HeldContent::Image {
                hash: hash_text,
                format,
                size,
                width,
                height,
                alt: None,
            }
        }
        Kind::Table => {
            let table = read_table(&bytes)?;
            HeldContent::Table {
                hash: hash_text,
                size,
                columns: table.columns,
                rows: count(table.rows.len()),
            }
        }
        Kind::Styled => {
            let spans = read_styled(&bytes)?;
            // The first span that names each link, by the link's name, for the check of the item's `links`.
            let mut first = std::collections::BTreeMap::new();
            for (index, span) in spans.iter().enumerate() {
                if let Some(name) = &span.link {
                    first.entry(name.as_str()).or_insert(index);
                }
            }
            let links: Vec<(String, usize)> = first
                .into_iter()
                .map(|(name, index)| (name.to_owned(), index))
                .collect();
            return Ok(Found {
                content: HeldContent::Styled {
                    hash: hash_text,
                    size,
                    spans: count(spans.len()),
                    links: links.iter().map(|(name, _)| name.clone()).collect(),
                },
                links,
            });
        }
        Kind::Code => {
            let view = read_code(&bytes)?;
            HeldContent::Code {
                hash: hash_text,
                size,
                lines: count(view.lines.len()),
                diff: view.diff,
            }
        }
        Kind::Draw => {
            let drawing = read_draw(&bytes)?;
            HeldContent::Draw {
                hash: hash_text,
                size,
                shapes: count(drawing.count()),
                view: drawing.view,
                drawn: drawing.size,
            }
        }
        // Its facts from its header, then its first sample decoded as the canvas will play it; the item's own fields
        // go beside them ([`keep_reading`]).
        Kind::Sound => {
            let facts = read_sound(&bytes)?;
            check_decodes(bytes, &facts)?;
            HeldContent::Sound {
                hash: Some(hash_text),
                size: Some(size),
                format: Some(facts.format),
                tone: None,
                synth: None,
                secs: facts.secs,
                rate: Some(facts.rate),
                channels: Some(facts.channels),
                label: None,
                looped: false,
                volume: None,
            }
        }
    };
    Ok(Found {
        content,
        links: Vec::new(),
    })
}

/// Whether the store's content `hash`, which `what` names, holds at most `most` bytes, as the disk says, before it is
/// read: past it, [`Code::TooLarge`] with `hint`; one the store lacks, [`Code::NoSuchContent`].
fn within(
    store: &dyn Keeps,
    hash: &ContentHash,
    most: u64,
    what: &str,
    hint: &str,
) -> Result<(), Failure> {
    let size = store
        .size(hash.as_str())
        .map_err(|error| not_in_store(hash, &error))?;
    if size > most {
        return Err(past_cap(what, hash, size, most, hint));
    }
    Ok(())
}

/// The failure of the store's content `hash`, which `what` names, that holds `size` bytes, past `most`, with `hint`.
fn past_cap(what: &str, hash: &ContentHash, size: u64, most: u64, hint: &str) -> Failure {
    Failure::new(
        Code::TooLarge,
        format!("{what} `{hash}` holds {size} bytes, past the cap of {most}"),
        hint,
    )
}

/// The failure for a content the store could not give back.
fn not_in_store(hash: &ContentHash, error: &io::Error) -> Failure {
    match error.kind() {
        io::ErrorKind::NotFound => Failure::new(
            Code::NoSuchContent,
            format!("the canvas's store has no content `{hash}`"),
            "put it first: `canvas content put` keeps a content and prints its hash, and `canvas content has` says \
             which hashes the store lacks",
        ),
        io::ErrorKind::InvalidData => Failure::new(
            Code::NoSuchContent,
            format!("the canvas's store holds only a spoiled copy of `{hash}`"),
            "put the content again with `canvas content put`, which mends the copy",
        ),
        _ => Failure::new(
            Code::Io,
            format!("the canvas could not read `{hash}` from its store: {error}"),
            "check the disk; the canvas's log may say more",
        ),
    }
}

/// An image's format and size, from the file decoded whole. Only its size is kept: the pixels go before a put waits
/// its turn at the store.
fn dimensions(file: &[u8]) -> Result<ImageFacts, Failure> {
    decode(file).map(|(format, decoded)| (format, decoded.width(), decoded.height()))
}

/// The format and size of the image `file`, whose content's hash is `hash`: as a decode found them before for the
/// same content ([`IMAGE_FACTS`]), or as [`dimensions`] finds them now, which are then remembered. Nothing is held
/// while it decodes.
fn dimensions_of(hash: &ContentHash, file: &[u8]) -> Result<ImageFacts, Failure> {
    let facts = || IMAGE_FACTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = facts().get(hash).copied() {
        return Ok(found);
    }
    let found = dimensions(file)?;
    let mut remembered = facts();
    if remembered.len() >= FACTS_KEPT {
        remembered.clear();
    }
    remembered.insert(hash.clone(), found);
    Ok(found)
}

/// A count as the protocol carries it.
fn count(number: usize) -> u64 {
    u64::try_from(number).unwrap_or(u64::MAX)
}

/// Decodes a PNG or JPEG file whole, within [`MAX_IMAGE_SIDE`] and [`MAX_IMAGE_PIXELS`], which are checked from its
/// header before any pixel is unpacked, and at most [`DECODES_AT_ONCE`] at a time.
pub fn decode(file: &[u8]) -> Result<(ImageFormat, DynamicImage), Failure> {
    let format = ImageFormat::sniff(file).ok_or_else(|| {
        Failure::new(
            Code::BadContent,
            "the image is neither a PNG nor a JPEG",
            "convert it to PNG or JPEG first",
        )
    })?;
    let file = match format {
        ImageFormat::Png => without_profile(file),
        ImageFormat::Jpeg => Cow::Borrowed(file),
    };
    let reader = || {
        let mut reader = ImageReader::with_format(
            Cursor::new(file.as_ref()),
            match format {
                ImageFormat::Png => image::ImageFormat::Png,
                ImageFormat::Jpeg => image::ImageFormat::Jpeg,
            },
        );
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_IMAGE_SIDE);
        limits.max_image_height = Some(MAX_IMAGE_SIDE);
        reader.limits(limits);
        reader
    };
    let broken = |error: image::ImageError| match error {
        image::ImageError::Limits(_) => too_large(format!(
            "the image is past what the canvas unpacks: {error}"
        )),
        _ => Failure::new(
            Code::BadContent,
            format!("the image does not decode: {error}"),
            "check that the file is a whole PNG or JPEG; open it in an image viewer, or export it again",
        ),
    };
    let (width, height) = reader().into_dimensions().map_err(broken)?;
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(too_large(format!(
            "the image has {width}x{height} pixels, past the {MAX_IMAGE_PIXELS} the canvas unpacks"
        )));
    }
    let _turn = Turn::take();
    Ok((format, reader().decode().map_err(broken)?))
}

/// A PNG file without its colour profile, its `iCCP` chunk. The canvas draws no profile, and the decoder would
/// unpack one whole, however large it unpacks, before it reads the image's size. A file without one comes back as it
/// is; a chunk cut short ends the file, and the decoder says what is wrong with it.
fn without_profile(file: &[u8]) -> Cow<'_, [u8]> {
    // Past the signature, each chunk is its data's length, its type, its data, and a CRC of four bytes.
    const SIGNATURE: usize = 8;
    let mut kept: Option<Vec<u8>> = None;
    let mut at = SIGNATURE;
    while let Some(head) = file.get(at..at + 8) {
        let length = usize::try_from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]))
            .unwrap_or(usize::MAX);
        let end = at.saturating_add(12).saturating_add(length).min(file.len());
        if &head[4..] == b"iCCP" {
            kept.get_or_insert_with(|| file[..at].to_vec());
        } else if let Some(kept) = &mut kept {
            kept.extend_from_slice(&file[at..end]);
        }
        at = end;
    }
    match kept {
        Some(mut kept) => {
            kept.extend_from_slice(file.get(at..).unwrap_or_default());
            Cow::Owned(kept)
        }
        None => Cow::Borrowed(file),
    }
}

fn too_large(message: String) -> Failure {
    Failure::new(
        Code::TooLarge,
        message,
        format!(
            "scale the image down to at most {MAX_IMAGE_SIDE} pixels a side and {MAX_IMAGE_PIXELS} pixels in all"
        ),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::control::tests::TestDir;
    use crate::store::Store;
    use image::{ImageEncoder, Rgba, RgbaImage};
    use symbios_canvas_protocol::{
        Bytes, Cell, Id, Links, MAX_STATE_TEXT_BYTES, MAX_STORE_BYTES, Span, StateValue,
    };

    /// A PNG file of `width` by `height` pixels.
    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let pixels = RgbaImage::from_pixel(width, height, Rgba([200, 40, 40, 255]));
        let mut file = Vec::new();
        image::codecs::png::PngEncoder::new(&mut file)
            .write_image(
                pixels.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        file
    }

    /// The CRC-32 a PNG chunk carries.
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffff_u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn item(id: &str, content: Content) -> Item {
        Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new(id).unwrap(),
            title: Some("A title".into()),
            caption: None,
            content,
        }
    }

    #[test]
    fn a_document_kept_in_a_batch_reads_its_own_drawing_back_for_the_shapes_its_tracks_name() {
        let dir = TestDir::new("items-batch-tracks");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let items: Vec<Item> = serde_json::from_value(serde_json::json!([
            {"id": "bars", "content": {"kind": "draw", "view": [0, 0, 640, 100], "shapes": [
                {"id": "playhead", "group": [{"rect": [-3, 0, 6, 100], "fill": "#0000ff"}]}
            ]}}
        ]))
        .unwrap();
        let clocks: Clocks =
            serde_json::from_value(serde_json::json!({"song": {"tempo": 120}})).unwrap();
        let moving = |shape: &str| -> Vec<Track> {
            serde_json::from_value(serde_json::json!([
                {"clock": "song", "item": "bars", "shape": shape, "property": "move",
                 "keys": [[0, [0, 0]], [16, [640, 0]]]}
            ]))
            .unwrap()
        };
        let keep = |batch: &crate::store::Batch<'_>, shape: &str| {
            keep_document(
                batch,
                None,
                &items,
                None,
                &State::default(),
                (&Default::default(), &[], &clocks),
                (&moving(shape), &[]),
            )
        };

        // The drawing is only written beside its place yet, and the batch reads it back all the same.
        let batch = store.batch();
        let refused = keep(&batch, "cursor").unwrap_err();
        drop(batch);
        let batch = store.batch();
        let kept = keep(&batch, "playhead").unwrap();
        let HeldContent::Draw { hash, .. } = &kept[0].content else {
            panic!("{:?}", kept[0].content);
        };
        let before = store.get(hash).is_ok();
        batch.settle().unwrap();

        assert_eq!(refused.code, Code::BadDocument);
        assert!(
            refused.problems.len() == 1
                && refused.problems[0]
                    .message
                    .contains("has no shape of the id `cursor`"),
            "{:?}",
            refused.problems
        );
        assert!(!before, "in the store only once its batch has settled");
        assert!(store.get(hash).is_ok());
    }

    #[test]
    fn an_image_is_decoded_once_for_its_content_and_its_facts_are_remembered_by_its_hash() {
        // A size no other test uses, so that its hash is this test's alone.
        let file = png(37, 23);
        let hash = ContentHash::of(&file);

        let first = dimensions_of(&hash, &file).unwrap();
        // The same content again is not decoded: the bytes given with its hash are not even looked at.
        let again = dimensions_of(&hash, b"not an image");
        let other = dimensions_of(&ContentHash::of(b"not an image"), b"not an image");

        assert_eq!(first, (ImageFormat::Png, 37, 23));
        assert_eq!(again.unwrap(), first);
        assert_eq!(other.unwrap_err().code, Code::BadContent);
    }

    #[test]
    fn each_kind_is_kept_in_the_store_and_held_by_its_hash_and_size() {
        let dir = TestDir::new("keep");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let file = png(3, 2);

        let text = keep(
            &store,
            &item(
                "note",
                Content::Text {
                    text: "the plan".into(),
                },
            ),
        )
        .unwrap();
        let image = keep(
            &store,
            &item(
                "figure",
                Content::Image {
                    image: Bytes(file.clone()),
                    alt: Some("a red patch".into()),
                },
            ),
        )
        .unwrap();
        let table = keep(
            &store,
            &item(
                "times",
                Content::Table {
                    columns: vec!["build".into()],
                    rows: vec![vec![Cell::Text("0.26.2".into())], vec![Cell::Empty]],
                },
            ),
        )
        .unwrap();

        assert_eq!(text.title.as_deref(), Some("A title"));
        let HeldContent::Text { hash, size } = &text.content else {
            panic!("{text:?}")
        };
        assert_eq!((store.get(hash).unwrap(), *size), (b"the plan".to_vec(), 8));
        let HeldContent::Image {
            hash,
            format,
            size,
            width,
            height,
            alt,
        } = &image.content
        else {
            panic!("{image:?}")
        };
        assert_eq!(store.get(hash).unwrap(), file);
        assert_eq!(
            (*format, *size, *width, *height, alt.as_deref()),
            (
                ImageFormat::Png,
                file.len() as u64,
                3,
                2,
                Some("a red patch")
            )
        );
        let HeldContent::Table {
            hash,
            columns,
            rows,
            ..
        } = &table.content
        else {
            panic!("{table:?}")
        };
        assert_eq!(
            store.get(hash).unwrap(),
            br#"{"columns":["build"],"rows":[["0.26.2"],[null]]}"#
        );
        assert_eq!((columns.clone(), *rows), (vec!["build".to_owned()], 2));
    }

    #[test]
    fn a_content_many_items_of_a_call_name_is_read_back_once_and_one_the_store_lacked_is_looked_for_again()
     {
        let dir = TestDir::new("read-back");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let file = png(5, 4);
        let hash = store.put(&file).unwrap();
        let lacking = ContentHash::of(b"carried later");
        let named = |id: &str, kind: Kind, hash: &ContentHash, alt: Option<&str>| {
            item(
                id,
                Content::Stored {
                    kind,
                    hash: hash.clone(),
                    alt: alt.map(str::to_owned),
                },
            )
        };
        let mut read = ReadBack::default();

        let first = keep_reading(
            &store,
            &named("a", Kind::Image, &hash, Some("one")),
            &mut read,
        );
        std::fs::remove_file(dir.join("store").join(hash.as_str())).unwrap();
        // The store no longer has it, but this call has read it already; another call reads it anew.
        let second = keep_reading(
            &store,
            &named("b", Kind::Image, &hash, Some("two")),
            &mut read,
        );
        let another_call = keep(&store, &named("c", Kind::Image, &hash, None));
        let before = keep_reading(&store, &named("d", Kind::Text, &lacking, None), &mut read);
        store.put(b"carried later").unwrap();
        let after = keep_reading(&store, &named("e", Kind::Text, &lacking, None), &mut read);

        let image = |alt: &str| HeldContent::Image {
            hash: hash.to_string(),
            format: ImageFormat::Png,
            size: file.len() as u64,
            width: 5,
            height: 4,
            alt: Some(alt.to_owned()),
        };
        assert_eq!(first.unwrap().content, image("one"));
        assert_eq!(
            second.unwrap().content,
            image("two"),
            "each item has its own words"
        );
        assert_eq!(another_call.unwrap_err().code, Code::NoSuchContent);
        assert_eq!(before.unwrap_err().code, Code::NoSuchContent);
        assert_eq!(
            after.unwrap().content,
            HeldContent::Text {
                hash: lacking.to_string(),
                size: 13
            }
        );
    }

    #[test]
    fn an_image_that_does_not_decode_is_refused_and_takes_no_room() {
        let dir = TestDir::new("keep-broken");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let mut cut = png(40, 40);
        cut.truncate(cut.len() / 2);

        let failure = keep(
            &store,
            &item(
                "figure",
                Content::Image {
                    image: Bytes(cut),
                    alt: None,
                },
            ),
        )
        .unwrap_err();

        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.starts_with("the image does not decode"),
            "{}",
            failure.message
        );
        assert_eq!(store.held(), 0);
    }

    /// An item of `kind` that names the content `hash`, with `alt` for an image.
    fn by_hash(kind: Kind, hash: &ContentHash, alt: Option<&str>) -> Item {
        item(
            "named",
            Content::Stored {
                kind,
                hash: hash.clone(),
                alt: alt.map(str::to_owned),
            },
        )
    }

    #[test]
    fn a_picture_past_one_calls_cap_is_held_from_the_store_and_each_kind_past_its_own_cap_is_refused_unread()
     {
        let dir = TestDir::new("keep-parted");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // A PNG of 3 by 2 pixels made past 16 MiB by a private chunk the decoder passes over, as a picture put in parts
        // (canvas #60) may be.
        let small = png(3, 2);
        let mut chunk = b"skIp".to_vec();
        chunk.resize(4 + MAX_CONTENT_BYTES + 1024, 7);
        let crc = crc32(&chunk);
        let mut large = small[..33].to_vec();
        large.extend_from_slice(&u32::try_from(chunk.len() - 4).unwrap().to_be_bytes());
        large.extend_from_slice(&chunk);
        large.extend_from_slice(&crc.to_be_bytes());
        large.extend_from_slice(&small[33..]);
        let picture = store.put(&large).unwrap();

        let held = keep(&store, &by_hash(Kind::Image, &picture, None)).unwrap();

        assert_eq!(
            held.content,
            HeldContent::Image {
                hash: picture.to_string(),
                format: ImageFormat::Png,
                size: large.len() as u64,
                width: 3,
                height: 2,
                alt: None,
            }
        );
        // A text as long is past a text's cap, and refused by its length before it is read: a copy the disk spoiled
        // would be told as lacking if it were read.
        let text = store.put(&vec![b'x'; large.len()]).unwrap();
        std::fs::write(store.dir().join(text.as_str()), vec![b'y'; large.len()]).unwrap();
        let refused = keep(&store, &by_hash(Kind::Text, &text, None)).unwrap_err();
        assert_eq!(
            (refused.code, refused.message),
            (
                Code::TooLarge,
                format!(
                    "the content `{text}` holds {} bytes, past the cap of {MAX_CONTENT_BYTES}",
                    large.len()
                )
            )
        );
        // A file past what a content put in parts holds, which no put makes, is refused unread as a picture, a sound
        // and a model alike: a file of holes, which takes no room on the disk.
        let past = ContentHash::of(b"past every cap");
        std::fs::File::create(store.dir().join(past.as_str()))
            .unwrap()
            .set_len(MAX_PARTED_BYTES + 1)
            .unwrap();
        for kind in [Kind::Image, Kind::Sound] {
            let refused = keep(&store, &by_hash(kind, &past, None)).unwrap_err();
            assert_eq!(refused.code, Code::TooLarge, "{kind:?}");
            assert!(
                refused
                    .message
                    .ends_with(&format!("past the cap of {MAX_PARTED_BYTES}")),
                "{refused:?}"
            );
        }
        let refused = ReadBack::default().model(&store, &past).unwrap_err();
        assert_eq!(
            (refused.code, refused.message),
            (
                Code::TooLarge,
                format!(
                    "the model `{past}` holds {} bytes, past the cap of {MAX_PARTED_BYTES}",
                    MAX_PARTED_BYTES + 1
                )
            )
        );
    }

    #[test]
    fn a_file_beside_a_gltf_past_what_a_content_put_in_parts_holds_is_refused_by_its_length_unread()
    {
        let dir = TestDir::new("keep-model-file-past");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // A file of holes, which takes no room on the disk, past what a content put in parts holds, under the name the
        // glTF gives its buffer: no put makes one, and read, it would be told as a spoiled copy, lacking.
        let past = ContentHash::of(b"a file beside, past every cap");
        std::fs::File::create(store.dir().join(past.as_str()))
            .unwrap()
            .set_len(MAX_PARTED_BYTES + 1)
            .unwrap();
        let gltf = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                           "min": [0, 0, 0], "max": [0, 0, 0]}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36, "uri": format!("{past}.bin")}]
        })
        .to_string()
        .into_bytes();
        let model = store.put(&gltf).unwrap();

        let refused = ReadBack::default().model(&store, &model).unwrap_err();

        assert_eq!(
            (refused.code, refused.message),
            (
                Code::TooLarge,
                format!(
                    "the model's file `{past}` holds {} bytes, past the cap of {MAX_PARTED_BYTES}",
                    MAX_PARTED_BYTES + 1
                )
            )
        );
        assert_eq!(refused.hint, MODEL_HINT);
    }

    #[test]
    fn a_content_named_by_its_hash_is_read_from_the_store_and_held_as_a_put_of_it_would_be() {
        let dir = TestDir::new("keep-by-hash");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let file = png(3, 2);
        let table = Content::Table {
            columns: vec!["build".into()],
            rows: vec![vec![Cell::Text("0.26.2".into())], vec![Cell::Empty]],
        };
        let carried = [
            item(
                "a",
                Content::Text {
                    text: "the plan".into(),
                },
            ),
            item(
                "b",
                Content::Markdown {
                    markdown: "# The plan".into(),
                },
            ),
            item(
                "c",
                Content::Image {
                    image: Bytes(file.clone()),
                    alt: Some("a red patch".into()),
                },
            ),
            item("d", table.clone()),
        ];

        for put in carried {
            let held = keep(&store, &put).unwrap();
            let hash = store.put(&put.content.stored().unwrap()).unwrap();
            let alt = match &put.content {
                Content::Image { alt, .. } => alt.as_deref(),
                _ => None,
            };
            let kind = Kind::named(put.content.kind()).unwrap();
            let named = keep(&store, &by_hash(kind, &hash, alt)).unwrap();
            assert_eq!(named.content, held.content, "a {}", put.content.kind());
        }
        assert_eq!(
            store.held(),
            [8, 10, file.len(), table.stored().unwrap().len()]
                .iter()
                .sum::<usize>() as u64,
            "nothing was kept twice"
        );
    }

    #[test]
    fn a_content_named_by_a_hash_the_store_lacks_or_spoiled_or_of_another_kind_is_refused() {
        let dir = TestDir::new("keep-by-hash-refused");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = store.put(b"not a picture").unwrap();
        let latin1 = store.put(b"caf\xe9").unwrap();
        let csv = store.put(b"build,seconds\n0.26.2,41\n").unwrap();
        let spoiled = store.put(b"the plan").unwrap();
        std::fs::write(store.dir().join(spoiled.as_str()), b"the plaN").unwrap();

        let refused =
            |kind, hash: &ContentHash| keep(&store, &by_hash(kind, hash, None)).unwrap_err();

        let lacking = refused(Kind::Text, &ContentHash::of(b"never put"));
        assert_eq!(lacking.code, Code::NoSuchContent);
        assert!(
            lacking.hint.contains("canvas content put"),
            "{}",
            lacking.hint
        );
        let spoiled = refused(Kind::Text, &spoiled);
        assert_eq!(spoiled.code, Code::NoSuchContent);
        assert!(spoiled.message.contains("spoiled"), "{}", spoiled.message);
        assert_eq!(refused(Kind::Image, &text).code, Code::BadContent);
        let not_utf8 = refused(Kind::Markdown, &latin1);
        assert_eq!(not_utf8.code, Code::BadContent);
        assert!(
            not_utf8.message.contains("not UTF-8"),
            "{}",
            not_utf8.message
        );
        let not_a_table = refused(Kind::Table, &csv);
        assert_eq!(not_a_table.code, Code::BadContent);
        assert!(
            not_a_table.message.contains("not a table"),
            "{}",
            not_a_table.message
        );
    }

    #[test]
    fn a_styled_texts_spans_name_links_its_item_has_inline_and_by_hash_and_its_held_content_keeps_their_names()
     {
        let dir = TestDir::new("keep-links");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let spans: Vec<Span> = serde_json::from_value(serde_json::json!([
            {"text": "see "}, {"text": "the plan", "link": "plan"}, {"text": " and "},
            {"text": "the notes", "link": "notes"}, {"text": "again", "link": "plan"}
        ]))
        .unwrap();
        let hash = store
            .put(
                &Content::Styled {
                    spans: spans.clone(),
                }
                .stored()
                .unwrap(),
            )
            .unwrap();
        let links: Links = serde_json::from_value(serde_json::json!({
            "plan": [{"send": "plan"}], "notes": []
        }))
        .unwrap();
        let with_links = |mut item: Item, links: &Links| {
            item.links = links.clone();
            item
        };
        let only_plan: Links = serde_json::from_value(serde_json::json!({"plan": []})).unwrap();

        let inline = keep(
            &store,
            &with_links(
                item(
                    "a",
                    Content::Styled {
                        spans: spans.clone(),
                    },
                ),
                &links,
            ),
        )
        .unwrap();
        let named = keep(
            &store,
            &with_links(by_hash(Kind::Styled, &hash, None), &links),
        )
        .unwrap();
        // A put of the same item without the link `notes`, as a patch that takes it away would put it.
        let lacking_inline = keep(
            &store,
            &with_links(item("a", Content::Styled { spans }), &only_plan),
        )
        .unwrap_err();
        let lacking_named = keep(
            &store,
            &with_links(by_hash(Kind::Styled, &hash, None), &only_plan),
        )
        .unwrap_err();
        let on_text = keep(
            &store,
            &with_links(item("t", Content::Text { text: "a".into() }), &only_plan),
        )
        .unwrap_err();

        for held in [&inline, &named] {
            let HeldContent::Styled { links: names, .. } = &held.content else {
                panic!("{:?}", held.content);
            };
            assert_eq!(names, &["notes".to_owned(), "plan".to_owned()]);
            assert_eq!(held.links, links);
        }
        for refused in [lacking_inline, lacking_named] {
            assert_eq!(refused.code, Code::BadContent);
            assert!(
                refused
                    .message
                    .starts_with("`content.spans[3].link` names the link `notes`"),
                "{}",
                refused.message
            );
        }
        assert_eq!(on_text.code, Code::BadContent);
        assert!(
            on_text.message.contains("takes no `links`"),
            "{}",
            on_text.message
        );
    }

    #[test]
    fn of_two_missing_links_inline_and_by_hash_both_name_the_first_span_whatever_the_names_order() {
        let dir = TestDir::new("keep-links-order");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // The first span names the link that sorts last.
        let spans: Vec<Span> = serde_json::from_value(serde_json::json!([
            {"text": "x", "link": "zeta"}, {"text": "y", "link": "alpha"}
        ]))
        .unwrap();
        let hash = store
            .put(
                &Content::Styled {
                    spans: spans.clone(),
                }
                .stored()
                .unwrap(),
            )
            .unwrap();

        let inline = keep(&store, &item("a", Content::Styled { spans })).unwrap_err();
        let named = keep(&store, &by_hash(Kind::Styled, &hash, None)).unwrap_err();

        for refused in [inline, named] {
            assert_eq!(refused.code, Code::BadContent);
            assert!(
                refused
                    .message
                    .starts_with("`content.spans[0].link` names the link `zeta`"),
                "{}",
                refused.message
            );
        }
    }

    #[test]
    fn an_image_past_the_limits_is_refused_from_its_header() {
        // A PNG's header names its size: one that claims more pixels than the canvas unpacks is refused before any
        // pixel is read.
        let mut wide = png(1, 1);
        // The IHDR chunk's width and height follow the signature, the chunk's length and its type; its CRC, over
        // its type and its data, follows them.
        wide[16..20].copy_from_slice(&MAX_IMAGE_SIDE.to_be_bytes());
        wide[20..24].copy_from_slice(&MAX_IMAGE_SIDE.to_be_bytes());
        let crc = crc32(&wide[12..29]);
        wide[29..33].copy_from_slice(&crc.to_be_bytes());

        let failure = decode(&wide).unwrap_err();

        assert_eq!(failure.code, Code::TooLarge, "{}", failure.message);
        assert!(
            failure.hint.contains("scale the image down"),
            "{}",
            failure.hint
        );
    }

    #[test]
    fn a_pngs_colour_profile_is_dropped_before_it_is_decoded() {
        let plain = png(3, 2);
        // An iCCP chunk after the IHDR, which ends 33 bytes in: a profile's name, a nul, the compression method, and
        // its compressed data.
        let data = b"profile\0\0\x78\x9c\x03\x00\x00\x00\x00\x01";
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"iCCP");
        chunk.extend_from_slice(data);
        chunk.extend_from_slice(&crc32(&chunk[4..]).to_be_bytes());
        let with_profile = [&plain[..33], &chunk, &plain[33..]].concat();

        let dropped = without_profile(&with_profile);
        let decoded = decode(&with_profile).unwrap().1;

        assert!(matches!(dropped, Cow::Owned(_)));
        assert_eq!(dropped.as_ref(), plain.as_slice());
        assert!(
            matches!(without_profile(&plain), Cow::Borrowed(_)),
            "a file without one is not copied"
        );
        assert!(
            matches!(without_profile(&plain[..20]), Cow::Borrowed(_)),
            "a cut file is left to the decoder"
        );
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }

    #[test]
    fn no_more_images_than_allowed_decode_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static MOST: AtomicUsize = AtomicUsize::new(0);

        let threads: Vec<_> = (0..DECODES_AT_ONCE * 3)
            .map(|_| {
                std::thread::spawn(|| {
                    let _turn = Turn::take();
                    let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
                    MOST.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    NOW.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let most = MOST.load(Ordering::SeqCst);
        assert!(
            (1..=DECODES_AT_ONCE).contains(&most),
            "{most} decoded at once"
        );
    }

    #[test]
    fn a_documents_scenes_together_past_their_shadowed_lamps_are_told_at_the_scene_that_passes_them()
     {
        let dir = TestDir::new("items-document-lamps");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let lamps = |id: &str, count: usize| {
            item(
                id,
                serde_json::from_value(serde_json::json!({"kind": "scene",
                    "nodes": vec![serde_json::json!({"light": "point", "shadows": true}); count]}))
                .unwrap(),
            )
        };
        let keep = |items: &[Item]| {
            keep_document(
                &store,
                None,
                items,
                None,
                &State::default(),
                (&Default::default(), &[], &Default::default()),
                (&[], &[]),
            )
        };
        assert!(keep(&[lamps("a", 4), lamps("b", 4)]).is_ok());
        let refused = keep(&[lamps("a", 4), lamps("b", 4), lamps("c", 1)]).unwrap_err();
        let problems: Vec<_> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code, problem.message.as_str()))
            .collect();
        assert_eq!(
            problems,
            [(
                "items[2]",
                Code::TooLarge,
                "the board's scenes hold 9 point and spot lights that cast shadows, their models' among them, \
                 and a board's hold at most 8"
            )]
        );
    }

    #[test]
    fn a_calls_models_past_what_a_board_takes_are_refused_from_the_one_that_passes_it_and_none_after_it_is_read()
     {
        let dir = TestDir::new("items-document-decoded");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // A file of 800 KiB that each model names in a thousand buffers: about 781 MiB a model as the loader reads it,
        // so that two models keep within a board's 2 GiB and three pass it.
        let bin = vec![0_u8; 800 * 1024];
        let bin_hash = store.put(&bin).unwrap();
        let model = |name: &str| -> Vec<u8> {
            serde_json::json!({
                "asset": {"version": "2.0"},
                "scene": 0,
                "scenes": [{"nodes": [0]}],
                "nodes": [{"mesh": 0, "name": name}],
                "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
                "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                               "min": [0, 0, 0], "max": [0, 0, 0]}],
                "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
                "buffers": vec![serde_json::json!({"byteLength": bin.len(), "uri": format!("{bin_hash}.bin")}); 1000]
            })
            .to_string()
            .into_bytes()
        };
        let decoded = read_model(&model("one"), &mut |_: &ContentHash| Ok(Some(bin.clone())))
            .unwrap()
            .decoded;
        assert!(2 * decoded <= MAX_BOARD_DECODED && 3 * decoded > MAX_BOARD_DECODED);
        let scene = |id: &str, hash: &ContentHash| {
            item(
                id,
                serde_json::from_value(
                    serde_json::json!({"kind": "scene", "nodes": [{"model": hash.as_str()}]}),
                )
                .unwrap(),
            )
        };
        let keep = |items: &[Item]| {
            keep_document(
                &store,
                None,
                items,
                None,
                &State::default(),
                (&Default::default(), &[], &Default::default()),
                (&[], &[]),
            )
        };
        // Three models alike but for their node's name, each of three letters, so that each takes as many bytes.
        let models: Vec<ContentHash> = ["one", "two", "six"]
            .iter()
            .map(|name| store.put(&model(name)).unwrap())
            .collect();
        // A model the store lacks is refused as lacking when it is read.
        let lacking = ContentHash::of(b"a model never put");
        let alone = keep(&[scene("d", &lacking)]).unwrap_err();
        assert_eq!(alone.problems[0].code, Code::NoSuchContent, "{alone:?}");
        assert!(keep(&[scene("a", &models[0]), scene("b", &models[1])]).is_ok());
        // The third model takes the call's past a board's cap, and is refused as a board past it is; the lacking model
        // after it is not read, and is refused the same; a model read before stays read.
        let refused = keep(&[
            scene("a", &models[0]),
            scene("b", &models[1]),
            scene("c", &models[2]),
            scene("d", &lacking),
            scene("e", &models[1]),
        ])
        .unwrap_err();
        let past = board_decoded_failure(3 * decoded);
        let problems: Vec<_> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code, problem.message.as_str()))
            .collect();
        assert_eq!(
            problems,
            [
                ("items[2]", Code::TooLarge, past.message.as_str()),
                ("items[3]", Code::TooLarge, past.message.as_str())
            ]
        );
        assert!(
            past.message.starts_with(&format!(
                "the board's scenes show models that take {} bytes as the canvas reads them",
                3 * decoded
            )),
            "{past:?}"
        );
    }

    #[test]
    fn a_document_is_kept_whole_or_refused_with_every_problem_in_its_place() {
        let dir = TestDir::new("items-document");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let text = |id: &str, text: &str| item(id, Content::Text { text: text.into() });
        let layout = |wire: serde_json::Value| -> Node { serde_json::from_value(wire).unwrap() };
        let lacking = ContentHash::of(b"never put");

        let kept = keep_document(
            &store,
            Some("The plan"),
            &[text("a", "one"), text("b", "two")],
            Some(&layout(
                serde_json::json!({"row": [{"item": "a"}, {"item": "b"}]}),
            )),
            &State::from([(
                Id::new("bpm").unwrap(),
                symbios_canvas_protocol::StateValue::Number(90.0),
            )]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap();
        let refused = keep_document(
            &store,
            Some(&"t".repeat(symbios_canvas_protocol::MAX_LABEL_BYTES + 1)),
            &[
                text("a", "one"),
                by_hash(Kind::Image, &lacking, None),
                text("a", "again"),
                item(
                    "broken",
                    Content::Image {
                        image: Bytes(b"not an image".to_vec()),
                        alt: None,
                    },
                ),
            ],
            Some(&layout(serde_json::json!(
                {"row": [{"item": "a"}, {"item": "ghost"}, {"column": [{"item": "spirit"}]}]}
            ))),
            &State::from([(
                Id::new("key").unwrap(),
                symbios_canvas_protocol::StateValue::Text(
                    "w".repeat(symbios_canvas_protocol::MAX_STATE_TEXT_BYTES + 1),
                ),
            )]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        let ids: Vec<&str> = kept.iter().map(|held| held.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(refused.code, Code::BadDocument);
        let found: Vec<(&str, Option<&str>, Code)> = refused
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
                ("items[1]", Some("named"), Code::NoSuchContent),
                ("items[2]", Some("a"), Code::BadDocument),
                ("items[3]", Some("broken"), Code::BadContent),
                ("layout", None, Code::BadLayout),
                ("layout", None, Code::BadLayout),
                ("state.key", None, Code::TooLarge),
            ]
        );
        assert!(
            refused.problems[2].message.contains("items[0]"),
            "{}",
            refused.problems[2].message
        );
        assert!(
            refused.problems[4].message.contains("`ghost`")
                && refused.problems[5].message.contains("`spirit`"),
            "{:?}",
            refused.problems
        );
    }

    #[test]
    fn a_documents_controls_are_held_as_put_and_each_shows_a_value_its_state_declares_after_the_other_problems()
     {
        let dir = TestDir::new("items-document-controls");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let control = |id: &str, wire: &serde_json::Value| {
            item(id, serde_json::from_value(wire.clone()).unwrap())
        };
        let name = |name: &str| Id::new(name).unwrap();
        let tempo =
            serde_json::json!({"kind": "slider", "value": "bpm", "min": 40, "max": 200, "step": 5});
        let bpm = (name("bpm"), StateValue::Number(90.0));

        let kept = keep_document(
            &store,
            None,
            &[control("tempo", &tempo)],
            None,
            &State::from([bpm.clone()]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap();
        let refused = keep_document(
            &store,
            None,
            &[
                control(
                    "go",
                    &serde_json::json!({"kind": "button", "label": "Go", "value": "presses"}),
                ),
                control(
                    "broken",
                    &serde_json::json!({"kind": "slider", "value": "bpm", "min": 5, "max": 5}),
                ),
                control(
                    "loop",
                    &serde_json::json!({"kind": "toggle", "value": "key"}),
                ),
                control("tempo", &tempo),
            ],
            None,
            &State::from([
                bpm,
                (
                    name("key"),
                    StateValue::Text("w".repeat(MAX_STATE_TEXT_BYTES + 1)),
                ),
            ]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        assert_eq!(kept.len(), 1);
        assert!(matches!(kept[0].content, HeldContent::Control(_)));
        assert_eq!(
            serde_json::to_value(&kept[0].content).unwrap(),
            tempo,
            "a control is held as it was put"
        );
        let found: Vec<(&str, Option<&str>, Code)> = refused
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
                ("items[1]", Some("broken"), Code::BadContent),
                ("state.key", None, Code::TooLarge),
                ("items[0].content.value", Some("go"), Code::NoSuchState),
                ("items[2].content.value", Some("loop"), Code::BadDocument),
            ]
        );
        assert_eq!(
            refused.problems[3].message,
            "the toggle control shows `key`, which is text, and a toggle control shows true or false"
        );
    }

    #[test]
    fn an_item_with_a_fault_in_its_content_and_one_in_its_do_is_refused_for_its_content_as_the_command_line_does()
     {
        let dir = TestDir::new("items-content-before-do");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let wire = serde_json::json!({"kind": "slider", "value": "gain", "min": 5, "max": 1});
        let control: symbios_canvas_protocol::Control =
            serde_json::from_value(wire.clone()).unwrap();
        let mut slider = item("gain", serde_json::from_value(wire).unwrap());
        slider.actions = serde_json::from_value(serde_json::json!([{"send": "moved"}])).unwrap();

        let failure = keep(&store, &slider).unwrap_err();

        // The command line's `item` checks the content, then the `do` (crates/cli/src/document.rs): a slider's range,
        // and not "a slider takes no `do`".
        assert_eq!(failure, control.check().unwrap_err());
    }

    #[test]
    fn an_items_marks_are_checked_after_its_live_and_kept_with_its_mark_as_they_were_put() {
        let dir = TestDir::new("items-marks");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let marks = |wire: serde_json::Value| -> Vec<symbios_canvas_protocol::Mark> {
            serde_json::from_value(wire).unwrap()
        };
        let mut photo = item(
            "photo",
            Content::Image {
                image: Bytes(png(40, 30)),
                alt: None,
            },
        );
        photo.mark = true;
        photo.marks = marks(
            serde_json::json!([{"at": [4, 3], "size": [10, 8], "label": "here"}, {"at": [39, 29]}]),
        );
        let mut note = item("note", Content::Text { text: "a".into() });
        note.marks = marks(serde_json::json!([{"at": [1, 1]}]));
        let mut both = note.clone();
        both.live = serde_json::from_value(serde_json::json!({"enabled": true})).unwrap();
        let mut sized = photo.clone();
        sized.id = Id::new("sized").unwrap();
        sized.marks = marks(serde_json::json!([{"at": [1, 1], "size": [0, 1]}]));

        let kept = keep(&store, &photo).unwrap();
        let on_text = keep(&store, &note).unwrap_err();
        let live_first = keep(&store, &both).unwrap_err();
        let flat = keep(&store, &sized).unwrap_err();
        let refused = keep_document(
            &store,
            None,
            &[photo.clone(), note.clone(), sized.clone()],
            None,
            &State::new(),
            (&Keys::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        assert!(kept.mark);
        assert_eq!(kept.marks, photo.marks);
        assert_eq!(on_text, note.check_marks().unwrap_err());
        assert_eq!(on_text.code, Code::BadContent);
        // The command line checks the live properties, then the marks (crates/cli/src/document.rs).
        assert_eq!(live_first, both.check_live().unwrap_err());
        assert_eq!(flat.code, Code::BadContent);
        let found: Vec<(&str, Option<&str>, Code)> = refused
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
                ("items[1]", Some("note"), Code::BadContent),
                ("items[2]", Some("sized"), Code::BadContent),
            ]
        );
        assert!(
            refused.problems[1]
                .message
                .starts_with("`marks[0]` gives `size`"),
            "{}",
            refused.problems[1].message
        );
    }

    #[test]
    fn a_documents_keys_are_told_after_its_controls_values_as_the_command_line_tells_them() {
        let dir = TestDir::new("items-document-doing-order");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let gain = item(
            "gain",
            serde_json::from_value(
                serde_json::json!({"kind": "slider", "value": "gain", "min": 0, "max": 1}),
            )
            .unwrap(),
        );
        let keys: Keys =
            serde_json::from_value(serde_json::json!({"Foo": [{"send": "foo"}]})).unwrap();

        let refused = keep_document(
            &store,
            None,
            &[gain],
            None,
            &State::new(),
            (&keys, &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        let found: Vec<(&str, Code)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            found,
            [
                ("items[0].content.value", Code::NoSuchState),
                ("keys", Code::BadDocument)
            ]
        );
    }

    #[test]
    fn a_documents_pages_turn_on_numbers_its_state_declares_told_at_the_layout_last() {
        let dir = TestDir::new("items-document-pages");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let name = |name: &str| Id::new(name).unwrap();
        let items = [
            item("one", Content::Text { text: "one".into() }),
            item("two", Content::Text { text: "two".into() }),
        ];
        let layout: Node = serde_json::from_value(serde_json::json!({"row": [
            {"pages": [{"item": "one"}], "page": "slide"},
            {"scroll": {"pages": [{"item": "two"}], "page": "mood"}}
        ]}))
        .unwrap();

        let refused = keep_document(
            &store,
            None,
            &items,
            Some(&layout),
            &State::from([(name("mood"), StateValue::Bool(true))]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();
        let kept = keep_document(
            &store,
            None,
            &items,
            Some(&layout),
            &State::from([
                (name("mood"), StateValue::Number(1.0)),
                (name("slide"), StateValue::Number(0.0)),
            ]),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap();

        let found: Vec<(&str, Code, &str)> = refused
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code, problem.message.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "layout",
                    Code::NoSuchState,
                    "the pages node at layout.row[0] turns on `slide`, which the board's state does not declare"
                ),
                (
                    "layout",
                    Code::BadDocument,
                    "the pages node at layout.row[1].scroll turns on `mood`, which is true or false, and a pages \
                     node turns on a number"
                ),
            ]
        );
        assert_eq!(kept.len(), 2);
    }

    /// 16 texts, each with a `shown` of 256 nodes, 4,096 together: a board's expressions at their cap.
    pub(crate) fn at_the_expressions_cap() -> Vec<Item> {
        let shown = serde_json::json!({"and": vec![serde_json::json!({"value": "on"}); 255]});
        (0..16)
            .map(|number| Item {
                live: serde_json::from_value(serde_json::json!({ "shown": shown })).unwrap(),
                ..item(&format!("t{number}"), Content::Text { text: "t".into() })
            })
            .collect()
    }

    #[test]
    fn a_documents_expressions_keep_to_their_cap_together_told_last_at_the_one_that_passes_it() {
        let dir = TestDir::new("items-document-expressions");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let state = State::from([(Id::new("on").unwrap(), StateValue::Bool(true))]);
        let full = at_the_expressions_cap();
        let kept = keep_document(
            &store,
            None,
            &full,
            None,
            &state,
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap();
        assert_eq!(kept.len(), 16, "at the cap");

        // One node more: a 17th item with a `shown` of 1 node.
        let mut one_more = full.clone();
        one_more.push(Item {
            live: serde_json::from_value(serde_json::json!({"shown": {"value": "on"}})).unwrap(),
            ..item("more", Content::Text { text: "m".into() })
        });
        let refused = keep_document(
            &store,
            None,
            &one_more,
            None,
            &state,
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();
        assert_eq!(refused.problems.len(), 1);
        let problem = &refused.problems[0];
        assert_eq!(
            (
                problem.at.as_str(),
                problem.item.as_ref().map(Id::as_str),
                problem.code
            ),
            ("items[16].live.shown", Some("more"), Code::TooLarge)
        );
        assert_eq!(
            problem.message,
            "the board's expressions hold 4097 nodes together, past the 4096 a board's expressions hold, and this \
             one, of 1, takes them past it"
        );

        // A 17th item: a title of 2 nodes, which takes them past the cap, and a caption of 1 that names a value the
        // state lacks, which is told first.
        let mut past = full;
        past.push(Item {
            live: serde_json::from_value(serde_json::json!({
                "title": {"format": ["{}", {"value": "on"}]},
                "caption": {"value": "gone"},
            }))
            .unwrap(),
            ..item("past", Content::Text { text: "p".into() })
        });
        let refused = keep_document(
            &store,
            None,
            &past,
            None,
            &state,
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        let found: Vec<(&str, Option<&str>, Code)> = refused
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
                ("items[16].live.caption", Some("past"), Code::NoSuchState),
                ("items[16].live.title", Some("past"), Code::TooLarge),
            ]
        );
        assert_eq!(
            refused.problems[1].message,
            "the board's expressions hold 4099 nodes together, past the 4096 a board's expressions hold, and this \
             one, of 2, takes them past it"
        );
    }

    #[test]
    fn a_documents_marks_keep_to_their_cap_together_told_after_its_items_problems_and_before_its_expressions()
     {
        use symbios_canvas_protocol::{MAX_BOARD_MARKS, MAX_MARKS, Mark};
        let dir = TestDir::new("items-document-marks");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let state = State::from([(Id::new("on").unwrap(), StateValue::Bool(true))]);
        let rings = |count: usize| {
            vec![
                Mark {
                    at: [1.0, 1.0],
                    size: None,
                    label: None,
                };
                count
            ]
        };
        let image = |id: &str, marks: usize| Item {
            marks: rings(marks),
            ..item(
                id,
                Content::Image {
                    image: Bytes(png(8, 6)),
                    alt: None,
                },
            )
        };
        // Ten images of 100 marks: the board's marks at their cap.
        let full: Vec<Item> = (0..MAX_BOARD_MARKS / MAX_MARKS)
            .map(|number| image(&format!("p{number}"), MAX_MARKS))
            .collect();
        let check = |items: &[Item]| {
            keep_document(
                &store,
                None,
                items,
                None,
                &state,
                (&Default::default(), &[], &Default::default()),
                (&[], &[]),
            )
        };
        assert_eq!(check(&full).unwrap().len(), 10, "at the cap");

        // After them: the board's expressions at their cap, a text with marks, a problem of its own, and an image
        // with one mark more than the board's cap and one node more than its expressions'.
        let mut past = full;
        past.extend(at_the_expressions_cap());
        past.push(Item {
            marks: rings(1),
            ..item("note", Content::Text { text: "n".into() })
        });
        past.push(Item {
            live: serde_json::from_value(serde_json::json!({"shown": {"value": "on"}})).unwrap(),
            ..image("more", 1)
        });
        let refused = check(&past).unwrap_err();
        let found: Vec<(&str, Option<&str>, Code)> = refused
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
                ("items[26]", Some("note"), Code::BadContent),
                ("items[27].marks", Some("more"), Code::TooLarge),
                ("items[27].live.shown", Some("more"), Code::TooLarge),
            ],
            "the item's own problem, then the board's marks, then its expressions, last"
        );
        assert_eq!(
            refused.problems[1].message,
            "the board's images hold 1001 marks together, past the 1000 a board's images hold, and this item, with \
             1, takes them past it"
        );
    }

    #[test]
    fn too_many_items_are_not_read_and_a_full_store_ends_a_document_as_the_canvas_failing() {
        let dir = TestDir::new("items-document-limits");
        let store = Store::open(&dir.join("store"), 4).unwrap();
        let many: Vec<Item> = (0..=MAX_BOARD_ITEMS)
            .map(|number| {
                item(
                    &format!("i{number}"),
                    Content::Text {
                        text: "far more than the store takes".into(),
                    },
                )
            })
            .collect();

        let too_many = keep_document(
            &store,
            None,
            &many,
            None,
            &State::new(),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();
        let full = keep_document(
            &store,
            None,
            &many[..1],
            None,
            &State::new(),
            (&Default::default(), &[], &Default::default()),
            (&[], &[]),
        )
        .unwrap_err();

        assert_eq!(too_many.code, Code::BadDocument);
        let problem = &too_many.problems[..];
        assert_eq!(problem.len(), 1, "{problem:?}");
        assert_eq!(
            (problem[0].at.as_str(), problem[0].code),
            ("items", Code::TooLarge)
        );
        assert_eq!(store.held(), 0, "none of them was read");
        assert_eq!(full.code, Code::StoreFull);
        assert!(full.problems.is_empty());
    }
}
