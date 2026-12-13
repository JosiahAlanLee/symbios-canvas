//! `canvas compare` (canvas #24): a before and an after on one board, as a wipe from one picture to the other, or as
//! two 3D views that turn together, each with its label.
//!
//! It is written of the canvas's blocks alone, as the plan's "A small canvas, a growing kit" asks. The two pictures are
//! two images in one place of `layers`, the after over the before, its live `clip_left` following the board's value
//! [`WIPE`]: the before shows left of the line and the after right of it. A slider of the value goes under them, keys
//! on the board move it, and a drawing over the pictures puts a label at each upper corner, white words on a dark patch
//! the canvas draws round them as it measures them (a text's `background`), readable over any picture. A window
//! narrower than the pictures narrows the layers, labels and all, keeping their shape, as the canvas narrows any
//! layers whose places reach past their room. Where the line stands is a value of the board's state, which the agent reads with `canvas
//! state get` and a snapshot draws anywhere with `--state wipe=<value>`.
//!
//! The two pictures are shown at one size, so that the line falls at one place of both: the narrower one's, read from
//! each file's header ([`shown_size`]). The narrower picture is then drawn at its own size, as the canvas never draws an
//! image larger than it is, and the wider one narrowed to it, keeping its shape. A picture named by its hash has a size
//! the command line cannot read, as it reads no content back from the canvas, so `--size` gives it, and both pictures
//! must be at least that wide: a narrower one would be drawn at its own width, in a box of its own, and the line would
//! fall at another place of it. For files, a `--size` wider than the narrower picture is refused for that reason.
//!
//! With `--scenes`, the two are models, each alone in a scene item, side by side, whose cameras name the same values of
//! the board's state, [`YAW`] and [`PITCH`], so that the person turns both at once; each is labelled by its title.

use std::path::Path;

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::scene::{SCENE_PITCH, SCENE_YAW, image_size};
use symbios_canvas_protocol::{Code, ContentHash, Failure, Id, ImageFormat, Size};

use super::Written;
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT};
use crate::content::read_up_to;
use crate::words::{Takes, Words, id, refused};

/// What `canvas compare` takes.
pub const TAKES: Takes = Takes {
    name: "compare",
    usage: "canvas compare <board> <before> <after> [--before <words>] [--after <words>] [--size <w>x<h>] \
            [--scenes] [--title <title>] [--show] [--snapshot <path>] [--session <session>]",
    arguments: &["<board>", "<before>", "<after>"],
    values: &["before", "after", "size", "title", SNAPSHOT, SESSION],
    flags: &["scenes", "show"],
    repeats: &[],
};

/// What `canvas compare` does, as `canvas help` says it.
pub const DOES: &str = "put a before and an after on a board, to compare. <before> and <after> are each a PNG or a \
                        JPEG file, or the hash of one the canvas keeps (`canvas content put`): the after is drawn \
                        over the before and cut at a line, the before showing left of it and the after right of it. \
                        The line stands at the board's value `wipe`, from 0, the left edge, to 1, the right one, 0.5 \
                        to start; a slider under the pictures moves it, and so do the arrow keys, by 0.05, or 0.01 \
                        with Shift, and Home and End. A label sits at each upper corner, \"Before\" and \"After\" \
                        unless --before and --after give the words, at most 40 characters each, set smaller when \
                        they would not fit half the pictures' width. Both are shown at one size, the narrower \
                        picture's, which the command reads from each file; give --size <w>x<h>, in points, each side \
                        64 to 2048, to choose a smaller one, or for a picture named by its hash, which must then be at \
                        least that wide, as must the other: the canvas draws no picture larger than it is, so a \
                        narrower one would not meet the line. A window narrower than the pictures shows them \
                        narrowed to its width, labels and all. With --scenes, the two are models instead, GLB or \
                        glTF files or hashes, each alone in a 3D view, side by side, titled by its label, whose cameras name the \
                        board's values `yaw` and `pitch`, so that the person turns both at once; --size is then each \
                        view's size. The board becomes this and nothing else, as `board apply` makes a board what a \
                        document says, its values starting again, with the title \"Before and after\" unless --title \
                        gives one; --show brings its tab to the front, and --snapshot <path> draws it to that file \
                        once it is applied, as for `board apply`. A file past 16 MiB is sent in parts. The answer \
                        adds `compare`: the board's values it reads from, and how to read and set them";

/// An example of `canvas compare`, as a shell takes it.
pub const EXAMPLE: &str =
    "canvas compare hair before.png after.png --before 0.26.1 --after 0.26.2 --show";

/// The board's value that says where the line stands: from 0, the left edge of the pictures, to 1, the right one.
pub const WIPE: &str = "wipe";

/// Where the line stands as the board is applied: halfway.
const WIPE_START: f64 = 0.5;

/// The board's values the cameras of the two views name, with `--scenes`: where they look from, round and up.
pub const YAW: &str = "yaw";

/// See [`YAW`].
pub const PITCH: &str = "pitch";

/// The item of the picture or the view before.
pub const BEFORE: &str = "before";

/// The item of the picture or the view after.
pub const AFTER: &str = "after";

/// The drawing of the two labels, over the pictures.
pub const LABELS: &str = "labels";

/// The slider of [`WIPE`].
pub const SLIDER: &str = "slider";

/// The board's title when `--title` gives none.
const TITLE: &str = "Before and after";

/// The most characters a label's words hold, which keeps the two apart over a picture of a few hundred points.
const MOST_LABEL_CHARS: usize = 40;

/// The longest side the canvas draws an image at, in points, as it holds a picture it makes ready.
const DISPLAY_SIDE: f64 = 2_048.0;

/// The shortest side `--size` takes, in points: below it the labels and the slider have no room to speak of.
const LEAST_SIDE: f64 = 64.0;

/// How many of a file's first bytes are read for its size: a JPEG's frame header comes after its metadata, which may
/// be long.
const HEAD_BYTES: usize = 4 * 1024 * 1024;

/// The room a place of the layers gives beyond what it holds, in points: the canvas draws an item 8 points below the
/// top of its place, which would cut as much off the picture's bottom, and the rest stands between the pictures and
/// the slider. Layers narrowed to a window narrow those 8 points with them, so the room holds in any window.
const ROOM: f64 = 16.0;

/// A label's words' height, in points, when they fit: the drawing's default text size.
const LABEL_TEXT: f64 = 16.0;

/// From a picture's edge to a label's patch, in points.
const LABEL_MARGIN: f64 = 8.0;

/// How far the canvas draws a text's patch past its words on each side, as a share of their height: its own margin,
/// a quarter.
const PATCH_MARGIN: f64 = 0.25;

/// How tall a label's patch is, as a share of its words' height: a line of words, which the canvas lays out about 1.25
/// times as tall as their size, and the patch's margin above and below; on the generous side, so that the drawing's
/// edge never cuts the patch.
const PATCH_HEIGHT: f64 = 1.25 + 2.0 * PATCH_MARGIN + 0.25;

/// A generous estimate of how wide a character of a label is, as a share of its height: wider than the font's widest
/// letters, `W` about 0.93 and `M` about 0.87. The canvas measures the words for their patch; the estimate only sets
/// long words smaller, so that the two labels never meet over the pictures.
const CHAR_WIDTH: f64 = 0.95;

/// The opacity of a label, its words and its patch: the picture shows faintly through the patch, and the white words
/// read over it.
const LABEL_OPACITY: f64 = 0.8;

/// A picture or a model, as the words name it: a file, or the hash of one the canvas keeps.
#[derive(Debug, Clone, PartialEq)]
enum Source<'w> {
    File(&'w str),
    Hash(ContentHash),
}

impl<'w> Source<'w> {
    /// What `word` names: a hash when it reads as one and no file has that name, a file otherwise.
    fn of(word: &'w str) -> Self {
        match word.parse::<ContentHash>() {
            Ok(hash) if !Path::new(word).exists() => Self::Hash(hash),
            _ => Self::File(word),
        }
    }
}

/// The board `canvas compare` applies: the one its words name.
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.argument(0))
}

/// What `canvas compare` writes from its words, reading the size of each picture from the head of its file, its path
/// as the process takes it, a relative one from the directory the command runs in: two pictures and a slider
/// ([`pictures`]), or with `--scenes` two views ([`scenes`]); the title, `--title` or [`TITLE`]; the tab brought to
/// the front with `--show`; and every value starting again, as the command says where the line stands and where the
/// views look from. A `--size` with a side below [`LEAST_SIDE`] or past [`DISPLAY_SIDE`], or wider than a picture in
/// a file ([`given_size`]), is refused before anything is sent.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let board = board(words)?;
    let labels = [("before", "Before"), ("after", "After")].map(|(name, given)| {
        let words = words.value(name).unwrap_or(given);
        if words.chars().count() > MOST_LABEL_CHARS {
            return Err(refused(
                &TAKES,
                format!(
                    "`--{name}` holds more than {MOST_LABEL_CHARS} characters: give shorter words"
                ),
            ));
        }
        Ok(words)
    });
    let [before_label, after_label] = labels;
    let labels = [before_label?, after_label?];
    let size = words
        .value("size")
        .map(|word| {
            let size: Size = word.parse()?;
            let fits = |side: u32| (LEAST_SIDE..=DISPLAY_SIDE).contains(&f64::from(side));
            if fits(size.width) && fits(size.height) {
                Ok([f64::from(size.width), f64::from(size.height)])
            } else {
                Err(Failure::new(
                    Code::BadArguments,
                    format!(
                        "`--size {word}` is out of range: each side is {LEAST_SIDE} to {DISPLAY_SIDE} points"
                    ),
                    format!(
                        "give each side {LEAST_SIDE} to {DISPLAY_SIDE} points, such as 640x480: below {LEAST_SIDE} \
                         the labels and the slider have no room, and the canvas draws no picture larger than \
                         {DISPLAY_SIDE}"
                    ),
                ))
            }
        })
        .transpose()?;
    let sources = [Source::of(words.argument(1)), Source::of(words.argument(2))];
    let (document, compare) = if words.flag("scenes") {
        scenes(&board, &sources, labels, size)
    } else {
        let size = match size {
            Some(size) => given_size(size, &sources, env)?,
            None => shown_size(&sources, env)?,
        };
        pictures(&board, &sources, labels, size)
    };
    let mut document = document;
    document["title"] = json!(words.value("title").unwrap_or(TITLE));
    Ok(Written {
        document,
        show: words.flag("show"),
        reset_state: true,
        wait: None,
        adds: Map::from_iter([("compare".to_owned(), compare)]),
    })
}

/// The content of a picture or a model as a document names it: its file, which the command line sends when the canvas
/// lacks it, in parts past 16 MiB, or its hash.
fn content(source: &Source<'_>, model: bool) -> Value {
    match (source, model) {
        (Source::File(file), false) => json!({"kind": "image", "file": file}),
        (Source::Hash(hash), false) => json!({"kind": "image", "hash": hash.as_str()}),
        (Source::File(file), true) => json!({"file": file}),
        (Source::Hash(hash), true) => json!({"model": hash.as_str()}),
    }
}

/// The size both pictures are shown at, in points: the narrower one's, as the canvas draws an image, at most
/// [`DISPLAY_SIDE`] on its longer side; the height the taller of the two takes at that width, so that neither is cut.
/// Each size is read from its file's header ([`image_size`]); a picture named by its hash, or a file whose header says
/// no size, is refused, with `--size` as the way on.
fn shown_size(sources: &[Source<'_>; 2], env: &Env) -> Result<[f64; 2], Failure> {
    let mut sizes = Vec::with_capacity(2);
    for source in sources {
        let file = match source {
            Source::File(file) => *file,
            Source::Hash(hash) => {
                return Err(Failure::new(
                    Code::BadArguments,
                    format!(
                        "the size of the picture {hash} cannot be read: the command line reads no content back"
                    ),
                    "give --size <w>x<h>, the size in points to show both at, such as the picture's own size in \
                     pixels, at most as wide as the narrower of the two, as the canvas draws no picture larger \
                     than it is and the line would not meet a narrower one; or give the file in place of its hash",
                ));
            }
        };
        sizes.push(file_size(file, env)?);
    }
    let width = sizes
        .iter()
        .map(|[width, _]| *width)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(1.0);
    let height = sizes
        .iter()
        .map(|[w, h]| h * (width / w).min(1.0))
        .fold(0.0, f64::max)
        .ceil()
        .max(1.0);
    Ok([width, height])
}

/// The size, in points, the canvas draws the picture in `file` at, read from its header ([`image_size`]): its size in
/// pixels, held to [`DISPLAY_SIDE`] on its longer side, keeping its shape.
fn file_size(file: &str, env: &Env) -> Result<[f64; 2], Failure> {
    let (head, _) = read_up_to(Some(file), HEAD_BYTES, env)?;
    let size = ImageFormat::sniff(&head)
        .and_then(|format| image_size(format, &head))
        .filter(|[width, height]| *width > 0 && *height > 0)
        .ok_or_else(|| {
            Failure::new(
                Code::BadContent,
                format!(
                    "{file} says no size in its first {HEAD_BYTES} bytes, as a PNG or a JPEG does"
                ),
                "give a PNG or a JPEG, or give --size <w>x<h>, the size in points to show both at",
            )
        })?;
    let [width, height] = size.map(f64::from);
    let held = (DISPLAY_SIDE / width.max(height)).min(1.0);
    Ok([width * held, height * held])
}

/// `size`, given with `--size`, when no picture in a file is narrower than it: the canvas draws no picture larger than
/// it is, so a narrower one would be drawn at its own width, in a box of its own, and the line would fall at another
/// place of it than of the other. A picture named by its hash is taken as at least that wide, as the command says.
fn given_size(size: [f64; 2], sources: &[Source<'_>; 2], env: &Env) -> Result<[f64; 2], Failure> {
    for source in sources {
        if let Source::File(file) = source {
            let [width, _] = file_size(file, env)?;
            if size[0] > width.floor() {
                let width = width.floor();
                return Err(Failure::new(
                    Code::BadArguments,
                    format!(
                        "`--size` is {} points wide, and {file} is shown {width} points wide: the canvas draws no \
                         picture larger than it is, so the line would not meet it",
                        size[0]
                    ),
                    format!(
                        "give --size at most {width} points wide, such as {width}x{}, or leave it out to show both at \
                         the narrower picture's size",
                        size[1]
                    ),
                ));
            }
        }
    }
    Ok(size)
}

/// The board of two pictures at `size`, the after over the before in one place of `layers`, cut at the line [`WIPE`]
/// gives; the drawing of `labels` over them, at their upper corners; a slider of [`WIPE`] under them; and the keys
/// that move it: the arrows by 0.05, with Shift by 0.01, and Home and End to the edges. And what the answer adds.
fn pictures(
    board: &Id,
    sources: &[Source<'_>; 2],
    labels: [&str; 2],
    [width, height]: [f64; 2],
) -> (Value, Value) {
    let step = |by: f64| json!([{"step": WIPE, "by": by, "min": 0, "max": 1}]);
    let document = json!({
        "items": [
            {"id": BEFORE, "content": content(&sources[0], false)},
            {"id": AFTER, "content": content(&sources[1], false), "live": {"clip_left": {"value": WIPE}}},
            {"id": LABELS, "content": label_drawing(labels, width)},
            {"id": SLIDER, "content": {
                "kind": "slider", "label": "Before | after", "value": WIPE, "min": 0, "max": 1, "step": 0.01
            }}
        ],
        "layout": {"column": [
            {"layers": [
                {"item": BEFORE, "size": [width, height + ROOM]},
                {"item": AFTER, "size": [width, height + ROOM]},
                {"item": LABELS, "size": [width, label_height(labels, width) + ROOM]}
            ]},
            {"item": SLIDER}
        ]},
        "state": {WIPE: WIPE_START},
        "keys": {
            "ArrowLeft": step(-0.05),
            "ArrowRight": step(0.05),
            "Shift+ArrowLeft": step(-0.01),
            "Shift+ArrowRight": step(0.01),
            "Home": [{"set": {WIPE: 0}}],
            "End": [{"set": {WIPE: 1}}]
        }
    });
    let compare = json!({
        "value": WIPE,
        "start": WIPE_START,
        "size": [width, height],
        "items": {"before": BEFORE, "after": AFTER},
        "read": format!(
            "the before shows left of the line and the after right of it; the line stands at the value `{WIPE}`, \
             from 0, the left edge, to 1, the right one, which the person moves with the slider or the arrow keys. \
             `canvas state get {board}` reads where it stands, `canvas state set {board} {WIPE}=0.3` moves it, and \
             `canvas snapshot {board} --state {WIPE}=0.3 --out wipe.png` draws it there without moving it"
        )
    });
    (document, compare)
}

/// The size of the words of a label, in points, over pictures `width` points wide: [`LABEL_TEXT`], or smaller when a
/// generous estimate of how wide they are ([`CHAR_WIDTH`]), with their patch's margins, would pass the half of the
/// pictures their corner has, less [`LABEL_MARGIN`] at the edge and as much in the middle, so that the two labels
/// never meet.
fn label_size(words: &str, width: f64) -> f64 {
    let ems = words.chars().count() as f64 * CHAR_WIDTH + 2.0 * PATCH_MARGIN;
    let room = (width / 2.0 - 2.0 * LABEL_MARGIN).max(1.0);
    LABEL_TEXT.min(room / ems)
}

/// The height of the drawing of the labels over pictures `width` points wide: the taller patch, with [`LABEL_MARGIN`]
/// above and below it.
fn label_height(labels: [&str; 2], width: f64) -> f64 {
    let tallest = labels
        .iter()
        .map(|words| label_size(words, width))
        .fold(0.0, f64::max);
    tallest * PATCH_HEIGHT + 2.0 * LABEL_MARGIN
}

/// The drawing of the two labels over pictures `width` points wide, `before`'s at the left upper corner and `after`'s
/// at the right one: white words on a near black patch that the canvas draws round them as it measures them (a text's
/// `background`), as a colour given as `#rrggbb` is drawn as given in both themes, so that the words read over any
/// picture; each at its size ([`label_size`]).
fn label_drawing([before, after]: [&str; 2], width: f64) -> Value {
    let height = label_height([before, after], width);
    let label = |id: &str, words: &str, align: &str| {
        let size = label_size(words, width);
        // The words' corner, so that their patch, a quarter of their size larger each side, starts LABEL_MARGIN from
        // the pictures' edge and top.
        let inset = LABEL_MARGIN + PATCH_MARGIN * size;
        let x = if align == "left" {
            inset
        } else {
            width - inset
        };
        json!({"id": id, "text": words, "at": [x, inset], "size": size, "align": align, "valign": "top",
               "fill": "#ffffff", "background": "#101010", "opacity": LABEL_OPACITY})
    };
    json!({
        "kind": "draw",
        "view": [0, 0, width, height],
        "size": [width, height],
        "shapes": [label(BEFORE, before, "left"), label(AFTER, after, "right")]
    })
}

/// The board of two models, each alone in a scene item titled by its label, side by side, at `size` when given, whose
/// cameras name the values [`YAW`] and [`PITCH`], so that the person turns both at once, each framing its own model,
/// as the camera's distance and target are left out. And what the answer adds.
fn scenes(
    board: &Id,
    sources: &[Source<'_>; 2],
    labels: [&str; 2],
    size: Option<[f64; 2]>,
) -> (Value, Value) {
    let view = |id: &str, source: &Source<'_>, label: &str| {
        let mut scene = json!({
            "kind": "scene", "nodes": [content(source, true)], "camera": {"yaw": YAW, "pitch": PITCH}
        });
        if let Some(size) = size {
            scene["size"] = json!(size);
        }
        json!({"id": id, "title": label, "content": scene})
    };
    let document = json!({
        "items": [view(BEFORE, &sources[0], labels[0]), view(AFTER, &sources[1], labels[1])],
        "layout": {"row": [{"item": BEFORE}, {"item": AFTER}]},
        "state": {YAW: SCENE_YAW, PITCH: SCENE_PITCH}
    });
    let compare = json!({
        "values": [YAW, PITCH],
        "items": {"before": BEFORE, "after": AFTER},
        "read": format!(
            "the two views' cameras name the values `{YAW}` and `{PITCH}`, in degrees, so the person turns both at \
             once, and each zooms and pans on its own. `canvas state get {board}` reads where they look from, \
             `canvas state set {board} {YAW}=90` turns both, and `canvas snapshot {board} --state {YAW}=180 --out \
             back.png` draws them from behind without turning them"
        )
    });
    (document, compare)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;
    use crate::document;

    /// `line` as `canvas compare` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// A PNG's first bytes, its signature and its header, of `width` by `height` pixels: enough for its size.
    fn png_head(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0]);
        bytes
    }

    /// The item `id` of `document`.
    fn item<'a>(document: &'a Value, id: &str) -> &'a Value {
        document["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap_or_else(|| panic!("no item `{id}`"))
    }

    #[test]
    fn two_png_files_are_a_wipe_the_after_over_the_before_cut_at_the_value_wipe_with_a_slider_and_keys()
     {
        let dir = TestDir::new("compare-files");
        let (before, after) = (dir.join("before.png"), dir.join("after.png"));
        std::fs::write(&before, png_head(640, 480)).unwrap();
        // Of the same size, and not the same bytes, which the command line would send once.
        std::fs::write(&after, [png_head(640, 480), b"after".to_vec()].concat()).unwrap();
        let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
        let line = words(&["hair", before, after]);

        let written = write(&line, &Env::default()).unwrap();
        let document = &written.document;

        assert_eq!(board(&line), Ok(Id::new("hair").unwrap()));
        assert!(
            written.reset_state,
            "the line starts where the command says"
        );
        assert!(!written.show && written.wait.is_none());
        assert_eq!(document["title"], "Before and after");
        assert_eq!(document["state"], json!({"wipe": 0.5}));
        assert_eq!(
            item(document, "before"),
            &json!({"id": "before", "content": {"kind": "image", "file": before}})
        );
        assert_eq!(
            item(document, "after"),
            &json!({"id": "after", "content": {"kind": "image", "file": after},
                "live": {"clip_left": {"value": "wipe"}}})
        );
        // In one place, at one size, the labels over them, the slider under them.
        assert_eq!(
            document["layout"],
            json!({"column": [
                {"layers": [
                    {"item": "before", "size": [640.0, 496.0]},
                    {"item": "after", "size": [640.0, 496.0]},
                    {"item": "labels", "size": [640.0, 64.0]}
                ]},
                {"item": "slider"}
            ]})
        );
        assert_eq!(
            item(document, "slider")["content"],
            json!({"kind": "slider", "label": "Before | after", "value": "wipe", "min": 0, "max": 1, "step": 0.01})
        );
        assert_eq!(
            document["keys"]["ArrowRight"],
            json!([{"step": "wipe", "by": 0.05, "min": 0, "max": 1}])
        );
        assert_eq!(
            document["keys"]["Shift+ArrowLeft"],
            json!([{"step": "wipe", "by": -0.01, "min": 0, "max": 1}])
        );
        assert_eq!(document["keys"]["Home"], json!([{"set": {"wipe": 0}}]));
        assert_eq!(document["keys"]["End"], json!([{"set": {"wipe": 1}}]));
        // The answer tells the agent where the line stands and how to read it.
        let compare = &written.adds["compare"];
        assert_eq!(compare["value"], "wipe");
        assert_eq!(compare["start"], 0.5);
        assert_eq!(compare["size"], json!([640.0, 480.0]));
        let read = compare["read"].as_str().unwrap();
        for said in [
            "`canvas state get hair`",
            "canvas state set hair wipe=0.3",
            "--state wipe=0.3",
        ] {
            assert!(read.contains(said), "{said} in {read}");
        }
        // The document reads as `board apply` reads a file's, its two pictures files to send.
        let read = document::read_text(&document.to_string(), &Env::default()).unwrap();
        assert_eq!(read.files.len(), 2, "{:?}", read.files);
    }

    #[test]
    fn two_hashes_name_their_pictures_with_the_size_given_and_without_one_are_refused_with_the_way_on()
     {
        let (a, b) = (
            "0e7d91c4b2f35a6819e2d3c4b5a69788",
            "a0e7d91c4b2f35a6819e2d3c4b5a6978",
        );
        let written = write(
            &words(&[
                "cmp", a, b, "--size", "800x600", "--title", "Hair", "--show",
            ]),
            &Env::default(),
        )
        .unwrap();
        let document = &written.document;

        assert_eq!(
            item(document, "before")["content"],
            json!({"kind": "image", "hash": a})
        );
        assert_eq!(
            item(document, "after")["content"],
            json!({"kind": "image", "hash": b})
        );
        assert_eq!(
            document["layout"]["column"][0]["layers"][1]["size"],
            json!([800.0, 616.0])
        );
        assert_eq!(document["title"], "Hair");
        assert!(written.show);
        let read = document::read_text(&document.to_string(), &Env::default()).unwrap();
        assert!(read.files.is_empty(), "nothing to send");

        let refused = write(&words(&["cmp", a, b]), &Env::default()).unwrap_err();
        assert_eq!(refused.code, Code::BadArguments);
        assert!(refused.hint.contains("--size"), "{}", refused.hint);
        for size in ["0x600", "3000x10", "wide", "63x600", "600x63", "10x10"] {
            let refused =
                write(&words(&["cmp", a, b, "--size", size]), &Env::default()).unwrap_err();
            assert_eq!(refused.code, Code::BadArguments, "{size}");
        }
        // The least side is taken, and the refusal of one below it says why and what to give.
        write(&words(&["cmp", a, b, "--size", "64x64"]), &Env::default()).unwrap();
        let refused =
            write(&words(&["cmp", a, b, "--size", "10x10"]), &Env::default()).unwrap_err();
        assert!(
            refused.message.contains("64 to 2048"),
            "{}",
            refused.message
        );
        assert!(refused.hint.contains("64"), "{}", refused.hint);
        // Without `--size`, the way on says that both pictures must be at least as wide as it.
        let refused = write(&words(&["cmp", a, b]), &Env::default()).unwrap_err();
        assert!(
            refused.hint.contains("at most as wide as the narrower"),
            "{}",
            refused.hint
        );
        assert!(DOES.contains("must then be at least that wide, as must the other"));
    }

    #[test]
    fn a_size_wider_than_a_picture_in_a_file_is_refused_with_its_width_and_one_within_it_is_taken()
    {
        let dir = TestDir::new("compare-given");
        let file = |name: &str, bytes: Vec<u8>| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let (wide, half) = (
            file("wide.png", png_head(200, 100)),
            file("half.png", png_head(100, 50)),
        );
        let hash = "0e7d91c4b2f35a6819e2d3c4b5a69788";

        // The critic's case: the after drawn at 100 points of a box of 200 would meet the line nowhere.
        for line in [
            ["cmp", wide.as_str(), half.as_str(), "--size", "200x100"],
            ["cmp", half.as_str(), wide.as_str(), "--size", "101x64"],
            ["cmp", half.as_str(), hash, "--size", "150x100"],
        ] {
            let refused = write(&words(&line), &Env::default()).unwrap_err();
            assert_eq!(refused.code, Code::BadArguments, "{line:?}");
            assert!(
                refused.message.contains(half.as_str()),
                "{}",
                refused.message
            );
            assert!(
                refused.hint.contains("at most 100 points wide"),
                "{}",
                refused.hint
            );
        }
        // As wide as the narrower picture, or narrower, is taken; a hash beside a file is taken as wide enough.
        for (line, size) in [
            (
                ["cmp", wide.as_str(), half.as_str(), "--size", "100x64"],
                [100.0, 64.0],
            ),
            (
                ["cmp", wide.as_str(), half.as_str(), "--size", "64x200"],
                [64.0, 200.0],
            ),
            (
                ["cmp", wide.as_str(), hash, "--size", "200x100"],
                [200.0, 100.0],
            ),
        ] {
            let written = write(&words(&line), &Env::default()).unwrap();
            assert_eq!(written.adds["compare"]["size"], json!(size), "{line:?}");
        }
        // A picture past the canvas's longest side is held to it before it is compared.
        let huge = file("huge.png", png_head(4096, 1024));
        write(
            &words(&["cmp", &huge, &huge, "--size", "2048x512"]),
            &Env::default(),
        )
        .unwrap();
    }

    #[test]
    fn pictures_of_two_sizes_are_shown_at_the_narrower_ones_width_and_the_taller_ones_height_there()
    {
        let dir = TestDir::new("compare-sizes");
        let file = |name: &str, bytes: Vec<u8>| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let size = |before: &str, after: &str| {
            let written = write(&words(&["cmp", before, after]), &Env::default()).unwrap();
            written.adds["compare"]["size"].clone()
        };
        // A render at twice the pixels: both at the smaller one's size.
        let small = file("small.png", png_head(400, 300));
        let large = file("large.png", png_head(800, 600));
        assert_eq!(size(&small, &large), json!([400.0, 300.0]));
        assert_eq!(size(&large, &small), json!([400.0, 300.0]));
        // Another shape: the narrower one's width, and the height the taller takes at it.
        let tall = file("tall.png", png_head(800, 1000));
        assert_eq!(size(&small, &tall), json!([400.0, 500.0]));
        // A picture past the canvas's longest side is held to it, keeping its shape.
        let huge = file("huge.png", png_head(4096, 2048));
        assert_eq!(size(&huge, &huge), json!([2048.0, 1024.0]));
        // A JPEG's size is read from its frame header.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8];
        jpeg.extend(300u16.to_be_bytes());
        jpeg.extend(200u16.to_be_bytes());
        let jpeg = file("photo.jpg", jpeg);
        assert_eq!(size(&jpeg, &large), json!([200.0, 300.0]));
        // A file that says no size, or none at all, is refused.
        let words_only = file("notes.png", b"no picture".to_vec());
        let refused = write(&words(&["cmp", &words_only, &large]), &Env::default()).unwrap_err();
        assert_eq!(refused.code, Code::BadContent);
        let missing = dir.join("missing.png");
        let refused = write(
            &words(&["cmp", missing.to_str().unwrap(), &large]),
            &Env::default(),
        )
        .unwrap_err();
        assert_eq!(refused.code, Code::Io);
    }

    #[test]
    fn the_labels_are_the_words_given_at_the_upper_corners_on_patches_the_canvas_measures_set_smaller_when_long()
     {
        let (a, b) = (
            "0e7d91c4b2f35a6819e2d3c4b5a69788",
            "a0e7d91c4b2f35a6819e2d3c4b5a6978",
        );
        let labels = |line: &[&str]| {
            let written = write(&words(line), &Env::default()).unwrap();
            item(&written.document, "labels")["content"].clone()
        };

        let drawing = labels(&["cmp", a, b, "--size", "600x400"]);
        assert_eq!(drawing["view"], json!([0, 0, 600.0, 48.0]));
        assert_eq!(drawing["size"], json!([600.0, 48.0]));
        let [before, after] = [&drawing["shapes"][0], &drawing["shapes"][1]];
        // Each a text on a patch the canvas draws round its words, white on near black, at 16 points; no width guessed.
        for (label, id, words, align, x) in [
            (before, "before", "Before", "left", 12.0),
            (after, "after", "After", "right", 588.0),
        ] {
            assert_eq!(
                label,
                &json!({"id": id, "text": words, "at": [x, 12.0], "size": 16.0, "align": align, "valign": "top",
                        "fill": "#ffffff", "background": "#101010", "opacity": 0.8})
            );
        }
        // The drawing reads and keeps the rules a drawing does.
        let mut wire = drawing.clone();
        wire.as_object_mut().unwrap().remove("kind");
        let read: symbios_canvas_protocol::Drawing = serde_json::from_value(wire).unwrap();
        read.check().unwrap();

        let drawing = labels(&[
            "cmp", a, b, "--size", "600x400", "--before", "0.26.1", "--after", "0.26.2",
        ]);
        assert_eq!(drawing["shapes"][0]["text"], "0.26.1");
        assert_eq!(drawing["shapes"][1]["text"], "0.26.2");
        // Words that a generous 0.95 em a character, with their patch, would carry past the half of the pictures
        // their corner has, less the margins, are set smaller to fit it, so that the two labels never meet: forty W's
        // on 600 points, and the critic's twenty on 200.
        for (width, words) in [
            (600.0, "W".repeat(40)),
            (200.0, "W".repeat(20)),
            (64.0, "M".repeat(40)),
        ] {
            let size_word = format!("{width}x100");
            let drawing = labels(&[
                "cmp", a, b, "--size", &size_word, "--before", &words, "--after", &words,
            ]);
            let [before, after] = [&drawing["shapes"][0], &drawing["shapes"][1]];
            let size = before["size"].as_f64().unwrap();
            assert!(size < 16.0, "{width}: {size}");
            let reach = |label: &Value| {
                // Each label's words as wide as the estimate, with the patch's margins either side.
                let size = label["size"].as_f64().unwrap();
                let wide = words.chars().count() as f64 * 0.95 * size;
                let x = label["at"][0].as_f64().unwrap();
                match label["align"].as_str().unwrap() {
                    "left" => (x - 0.25 * size, x + wide + 0.25 * size),
                    _ => (x - wide - 0.25 * size, x + 0.25 * size),
                }
            };
            let ((left_start, left_end), (right_start, right_end)) = (reach(before), reach(after));
            assert!((left_start - 8.0).abs() < 1e-9 && (right_end - (width - 8.0)).abs() < 1e-9);
            assert!(
                left_end <= width / 2.0 - 8.0 + 1e-9 && right_start >= width / 2.0 + 8.0 - 1e-9,
                "{width}: {left_end} {right_start}"
            );
        }
        // Words that fit keep 16 points: "Before" on 300 points.
        let drawing = labels(&["cmp", a, b, "--size", "300x100"]);
        assert_eq!(drawing["shapes"][0]["size"], 16.0);

        let refused = write(
            &words(&["cmp", a, b, "--size", "600x400", "--after", &"x".repeat(41)]),
            &Env::default(),
        )
        .unwrap_err();
        assert_eq!(refused.code, Code::BadArguments);
        assert!(refused.message.contains("`--after`"), "{}", refused.message);
    }

    #[test]
    fn with_scenes_two_models_are_views_side_by_side_whose_cameras_name_the_same_values_each_titled()
     {
        let hash = "0e7d91c4b2f35a6819e2d3c4b5a69788";
        let line = words(&[
            "chairs",
            "old/chair.glb",
            hash,
            "--scenes",
            "--before",
            "v1",
            "--after",
            "v2",
        ]);
        let written = write(&line, &Env::default()).unwrap();
        let document = &written.document;

        assert_eq!(
            item(document, "before"),
            &json!({"id": "before", "title": "v1", "content": {
                "kind": "scene", "nodes": [{"file": "old/chair.glb"}], "camera": {"yaw": "yaw", "pitch": "pitch"}
            }})
        );
        assert_eq!(
            item(document, "after"),
            &json!({"id": "after", "title": "v2", "content": {
                "kind": "scene", "nodes": [{"model": hash}], "camera": {"yaw": "yaw", "pitch": "pitch"}
            }})
        );
        assert_eq!(
            document["layout"],
            json!({"row": [{"item": "before"}, {"item": "after"}]})
        );
        assert_eq!(document["state"], json!({"yaw": 30.0, "pitch": 20.0}));
        assert!(document.get("keys").is_none(), "no wipe");
        let compare = &written.adds["compare"];
        assert_eq!(compare["values"], json!(["yaw", "pitch"]));
        assert!(
            compare["read"]
                .as_str()
                .unwrap()
                .contains("`canvas state get chairs`")
        );
        // Each view at the size given.
        let sized = write(
            &words(&["chairs", hash, hash, "--scenes", "--size", "480x320"]),
            &Env::default(),
        )
        .unwrap();
        assert_eq!(
            item(&sized.document, "after")["content"]["size"],
            json!([480.0, 320.0])
        );
        assert_eq!(item(&sized.document, "before")["title"], "Before");
    }
}
