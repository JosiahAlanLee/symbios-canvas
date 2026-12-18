//! `canvas export` (canvas #57): a deck to one PNG a page, and a PDF of them; an animation to frames at a fixed step,
//! and a video of them. It asks the canvas for nothing new: each picture is a `snapshot` at a moment (canvas #51), so
//! the result is even whatever the machine was doing, and a deck's page is drawn as the full view draws it, alone and
//! fitted to the picture (`full`). The PDF and the video are put together on the command line's side, not by the
//! canvas: the PDF by the command line itself ([`crate::pdf`]), and the video by `ffmpeg`, which the machine must have.
//!
//! A deck's page is drawn at the value its `pages` node turns on that shows it: its index from 0, and for a deck of
//! `canvas slides` (its node `deck` turning on `slide`), the index plus every build a page may have, so that each page
//! is drawn whole, as Next leaves it. A frame is drawn at its time from the export's start, in seconds, as a position of
//! the clock at the tempo it has with the moment's values: so a ten-second animation at 30 frames a second is 300
//! frames, the last a 30th of a second before its end.
//!
//! Everything it is given is checked before the canvas is asked for anything, and the first picture is the call that
//! finds out whether the running canvas can draw it (`known::older_before`); the rest are sent as they are. A board that
//! changes while it is exported, its revision another in a later picture, is drawn on as it is, and the answer says
//! where it changed (`changed`), so that the agent can export again rather than lose what was drawn.

use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use symbios_canvas_protocol::{
    Board, Call, Code, Failure, Id, Moment, Node, Part, Request, Size, SnapshotTaken, State,
    StateRead, StateValue, socket_path,
};

use crate::Env;
use crate::client::Refusal;
use crate::commands::{SESSION, ask, named_values, sent, session, state_in_place, write_whole};
use crate::kit::slides;
use crate::pdf;
use crate::words::{Takes, Words, id, refused};

/// What `canvas export` takes.
pub const TAKES: Takes = Takes {
    name: "export",
    usage: "canvas export <board> --out <folder> (--pages [--pdf <path>] | --frames <fps> --to <seconds> \
            [--from <seconds>] [--clock <clock>] [--video <path>]) [--item <item>] [--size <width>x<height>] \
            [--state <name>=<value>]... [--session <session>]",
    arguments: &["<board>"],
    values: &[
        "out", "frames", "to", "from", "clock", "pdf", "video", "item", "size", "state", SESSION,
    ],
    flags: &["pages"],
    repeats: &["state"],
};

/// What `canvas export` does, as `canvas help` says it.
pub const DOES: &str = "draw one of the session's boards off screen picture by picture, as `canvas snapshot` does, \
                        into the folder --out names, made when it is not there: with --pages, a deck, one PNG a page \
                        of its layout's `pages` node, page-001.png on, each page whole, a deck of `canvas slides` with \
                        every build shown, and drawn as the full view draws it, the page alone and fitted, at --size \
                        or else one and a half pixels a point of the page's own size, 1920x1080 for the 1280x720 of \
                        `canvas slides`; with --pdf <path> the command line puts the pages together as a PDF, a page \
                        a picture at 96 pixels an inch. With --frames <fps>, an animation: a frame every 1/fps \
                        seconds from --from, 0 when not given, to before --to, frame-00001.png on, each the board, \
                        or --item alone, with its clock, --clock or its one, at the position that time gives at the \
                        clock's tempo, at --size or the window's; with --video <path> `ffmpeg` puts the frames \
                        together, its format from the file's ending, such as .mp4 or .webm. fps is 1 to 120, at most \
                        3600 frames. --state <name>=<value> puts a value in place in every picture, as for `canvas \
                        snapshot`. Nothing on the board the person sees moves. Everything given is checked before \
                        the first picture, a missing ffmpeg too. The answer says the folder, the pictures' `files`, \
                        their count, the first and the last, `size`, the board's `revision`, and for frames the \
                        `clock`, its `tempo` and the `beats` of the first and the last; a board that changed during \
                        the export adds `changed`, the revision it changed to and the first file that shows it, so \
                        that it can be exported again. Files of an earlier export in the folder are replaced, and \
                        others left";

/// An example of `canvas export`, as a shell takes it.
pub const EXAMPLE: &str = "canvas export talk --pages --out talk --pdf talk.pdf";

/// The most frames one export draws: two minutes at 30 a second.
pub const MOST_FRAMES: usize = 3600;

/// The most frames a second.
pub const MOST_FPS: f64 = 120.0;

/// A deck's page is drawn at this many pixels a point of its own size when no `--size` is given.
const PAGE_SCALE: f64 = 1.5;

/// What the export draws.
#[derive(Debug, Clone, PartialEq)]
enum Drawn {
    /// Each page of the board's `pages` node, and a PDF of them at `pdf` when given.
    Pages { pdf: Option<PathBuf> },
    /// Frames at `fps` a second from `from` to before `to` seconds, of the clock `clock` or the board's one, and a video
    /// of them at `video` when given, by the `ffmpeg` at `ffmpeg`.
    Frames {
        fps: f64,
        from: f64,
        to: f64,
        clock: Option<Id>,
        video: Option<(PathBuf, PathBuf)>,
    },
}

/// An export asked for, every word read and checked before the canvas is asked for anything.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    board: Id,
    folder: PathBuf,
    item: Option<Id>,
    size: Option<Size>,
    named: Vec<(Id, String)>,
    drawn: Drawn,
}

/// `canvas export`: the pictures written, and what the answer says of them; or why there are none.
pub fn run(words: &Words, env: &Env) -> Result<Value, Refusal> {
    let asked = read(words, env)?;
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    let get = Request::BoardGet {
        board: asked.board.clone(),
        revision: None,
    };
    // Nothing is asked without a session, which the canvas would refuse each call for.
    Call::new(session.clone(), get.clone()).require_session()?;
    fs::create_dir_all(&asked.folder).map_err(|error| {
        Failure::new(
            Code::Io,
            format!(
                "cannot make the folder {} for the export: {error}",
                asked.folder.display()
            ),
            "name a folder that can be made or written to",
        )
    })?;
    let board: Board = read_answer(
        "board_get",
        ask(&socket, &Call::new(session.clone(), get))?.into_result()?,
    )?;
    let values = if asked.named.is_empty() && matches!(asked.drawn, Drawn::Pages { .. }) {
        None
    } else {
        let get = Request::StateGet {
            board: asked.board.clone(),
            names: Vec::new(),
        };
        let read: StateRead = read_answer(
            "state_get",
            ask(&socket, &Call::new(session.clone(), get))?.into_result()?,
        )?;
        Some(read)
    };
    let named = match &values {
        Some(read) => state_in_place(&asked.board, asked.named.clone(), read)?,
        None => State::new(),
    };
    let mut export = Export {
        socket: &socket,
        session,
        revision: board.revision,
        folder: &asked.folder,
        written: Vec::new(),
        size: None,
        changed: None,
        asked_once: false,
    };
    match &asked.drawn {
        Drawn::Pages { pdf } => {
            let (node, page_name) = pages_node(&board)?;
            let Part::Pages { pages, .. } = &node.part else {
                unreachable!("pages_node finds a pages node");
            };
            let whole = if node
                .id
                .as_ref()
                .is_some_and(|id| id.as_str() == slides::DECK)
                && page_name.as_str() == slides::SLIDE
            {
                slides::MOST_PAGE_BUILDS as f64 * slides::BUILD
            } else {
                0.0
            };
            let size = asked
                .size
                .or_else(|| node.size.map(|size| scaled(size, PAGE_SCALE)));
            let count = pages.len();
            for page in 0..count {
                let mut state = named.clone();
                state.insert(page_name.clone(), StateValue::Number(page as f64 + whole));
                let moment = Moment {
                    clocks: Default::default(),
                    state,
                };
                export.picture(
                    Request::Snapshot {
                        board: asked.board.clone(),
                        item: asked.item.clone(),
                        size,
                        moments: Some(vec![moment]),
                        full: true,
                    },
                    &numbered("page", 3, page + 1, count),
                    (page + 1, count, "page"),
                )?;
            }
            if let Some(path) = pdf {
                pdf::write(&export.written, path)?;
            }
            let mut answer = export.answer(&asked.board);
            answer["pages"] = json!(count);
            if let Some(path) = pdf {
                answer["pdf"] = json!(path.to_string_lossy());
            }
            Ok(answer)
        }
        Drawn::Frames {
            fps,
            from,
            to,
            clock,
            video,
        } => {
            let Some(read) = values.as_ref() else {
                unreachable!("frames read the board's values");
            };
            let clock = match clock {
                Some(clock) if board.clocks.has(clock) => clock.clone(),
                Some(clock) => {
                    return Err(Failure::new(
                        Code::NoSuchClock,
                        format!("board `{}` declares no clock `{clock}`", asked.board),
                        format!(
                            "run `canvas state get {}` for the clocks it declares",
                            asked.board
                        ),
                    )
                    .into());
                }
                None => one_clock(&asked.board, &board)?,
            };
            let mut values = read.state.clone();
            values.extend(
                named
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
            let tempo = board
                .clocks
                .get(&clock)
                .and_then(|declared| declared.tempo_with(&|name| values.get(name)))
                .ok_or_else(|| {
                    Failure::new(
                        Code::BadArguments,
                        format!(
                            "clock `{clock}` has no tempo with the board's values: the value its tempo follows gives \
                             none from 1 to 1000"
                        ),
                        "give the value its tempo follows with --state <name>=<value>",
                    )
                })?;
            let count = frame_count(*fps, *from, *to);
            let beats = |frame: usize| (from + frame as f64 / fps) * tempo / 60.0;
            let last = beats(count - 1);
            for at in [beats(0), last] {
                if !at.is_finite() || at.abs() > symbios_canvas_protocol::clock::MAX_BEATS {
                    return Err(Failure::new(
                        Code::BadArguments,
                        format!(
                            "--from and --to give the clock `{clock}` a position of {at} beats at {tempo} beats a \
                             minute, past the 1000000 either side of 0 a clock stands within"
                        ),
                        "export a shorter time",
                    )
                    .into());
                }
            }
            for frame in 0..count {
                let moment = Moment {
                    clocks: [(clock.clone(), beats(frame))].into(),
                    state: named.clone(),
                };
                export.picture(
                    Request::Snapshot {
                        board: asked.board.clone(),
                        item: asked.item.clone(),
                        size: asked.size,
                        moments: Some(vec![moment]),
                        full: false,
                    },
                    &numbered("frame", 5, frame + 1, count),
                    (frame + 1, count, "frame"),
                )?;
            }
            if let Some((path, ffmpeg)) = video {
                put_together(ffmpeg, *fps, &asked.folder, count, path)?;
            }
            let mut answer = export.answer(&asked.board);
            answer["frames"] = json!(count);
            answer["fps"] = json!(fps);
            answer["from"] = json!(from);
            answer["to"] = json!(to);
            answer["clock"] = json!(clock);
            answer["tempo"] = json!(tempo);
            answer["beats"] = json!([beats(0), last]);
            if let Some((path, _)) = video {
                answer["video"] = json!(path.to_string_lossy());
            }
            Ok(answer)
        }
    }
}

/// The pictures of one export as they are taken: where they go and what they showed.
struct Export<'a> {
    socket: &'a Path,
    session: Option<Id>,
    /// The board's revision as the export began.
    revision: u64,
    folder: &'a Path,
    /// The files written so far, in their order.
    written: Vec<PathBuf>,
    /// The size of the pictures, as the first came.
    size: Option<(u32, u32)>,
    /// The first picture that showed another revision than [`Export::revision`]: that revision and the file's name.
    changed: Option<(u64, String)>,
    /// Whether a picture was asked for already, by the call that finds out whether the canvas can draw it.
    asked_once: bool,
}

impl Export<'_> {
    /// Takes the picture `request` asks for and writes it to `name` in the folder. `(number, count, what)` say which
    /// picture it is, for a person watching on a terminal.
    fn picture(
        &mut self,
        request: Request,
        name: &str,
        (number, count, what): (usize, usize, &str),
    ) -> Result<(), Refusal> {
        let call = Call::new(self.session.clone(), request);
        let reply = if std::mem::replace(&mut self.asked_once, true) {
            sent(self.socket, &call)?
        } else {
            ask(self.socket, &call)?
        };
        let taken: SnapshotTaken = read_answer("snapshot", reply.into_result()?)?;
        if taken.revision != self.revision && self.changed.is_none() {
            self.changed = Some((taken.revision, name.to_owned()));
        }
        let path = self.folder.join(name);
        write_whole(&path, &taken.png.0)?;
        self.size.get_or_insert((taken.width, taken.height));
        self.written.push(path);
        let stderr = std::io::stderr();
        if stderr.is_terminal() {
            // INTENTIONAL: a line for a person watching; nothing depends on it.
            let _ = write!(
                stderr.lock(),
                "\rcanvas export: {what} {number} of {count}{}",
                if number == count { "\n" } else { "" }
            );
        }
        Ok(())
    }

    /// What the answer says of every export of `board`: the board, its revision, the folder, the files and their
    /// size, and where the board changed, when it did.
    fn answer(&self, board: &Id) -> Value {
        let name = |path: Option<&PathBuf>| {
            path.and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
        };
        let mut answer = json!({
            "board": board,
            "revision": self.revision,
            "folder": self.folder.to_string_lossy(),
            "files": {
                "count": self.written.len(),
                "first": name(self.written.first()),
                "last": name(self.written.last()),
            },
            "size": self.size.map(|(width, height)| [width, height]),
        });
        if let Some((revision, from)) = &self.changed {
            answer["changed"] = json!({"revision": revision, "from": from});
        }
        answer
    }
}

/// The words of `canvas export` read and checked, the paths made absolute: the board, the folder, what is drawn and
/// how, and where the PDF or the video goes; `ffmpeg` found for a video. Anything wrong is refused before any call.
fn read(words: &Words, env: &Env) -> Result<Asked, Failure> {
    let takes = &TAKES;
    let board = id("board", words.argument(0))?;
    let folder = words
        .value("out")
        .ok_or_else(|| {
            refused(
                takes,
                "`export` needs --out, the folder to write the pictures into".to_owned(),
            )
        })
        .and_then(|out| absolute(out, "the folder --out names"))?;
    if folder.exists() && !folder.is_dir() {
        return Err(Failure::new(
            Code::Io,
            format!("{} is a file, not a folder", folder.display()),
            "name a folder for the pictures, which is made when it is not there",
        ));
    }
    let item = words
        .value("item")
        .map(|name| id("item", name))
        .transpose()?;
    let size = words.value("size").map(str::parse::<Size>).transpose()?;
    if let Some(size) = &size {
        size.check()?;
    }
    let named = named_values(takes, words.values("state"))?;
    let pages = words.flag("pages");
    let frames = words.value("frames");
    let only = |option: &str, with: &str| {
        Err(refused(
            takes,
            format!("--{option} goes with --{with} only"),
        ))
    };
    let drawn = match (pages, frames) {
        (true, Some(_)) | (false, None) => {
            return Err(refused(
                takes,
                "`export` draws either the pages of a deck, with --pages, or the frames of an animation, with \
                 --frames <fps>"
                    .to_owned(),
            ));
        }
        (true, None) => {
            for option in ["to", "from", "clock", "video"] {
                if words.value(option).is_some() {
                    return only(option, "frames");
                }
            }
            Drawn::Pages {
                pdf: words
                    .value("pdf")
                    .map(|path| file(path, "the PDF"))
                    .transpose()?,
            }
        }
        (false, Some(fps)) => {
            if words.value("pdf").is_some() {
                return only("pdf", "pages");
            }
            let fps = number(fps)
                .filter(|fps| *fps > 0.0 && *fps <= MOST_FPS)
                .ok_or_else(|| {
                    refused(
                        takes,
                        format!(
                            "--frames takes the frames a second, more than 0 and at most {MOST_FPS}, not `{fps}`"
                        ),
                    )
                })?;
            let to = words
                .value("to")
                .ok_or_else(|| {
                    refused(
                        takes,
                        "--frames needs --to, the second the frames end before".to_owned(),
                    )
                })
                .and_then(|to| {
                    number(to)
                        .ok_or_else(|| refused(takes, format!("--to takes seconds, not `{to}`")))
                })?;
            let from = match words.value("from") {
                Some(from) => number(from)
                    .ok_or_else(|| refused(takes, format!("--from takes seconds, not `{from}`")))?,
                None => 0.0,
            };
            if to <= from {
                return Err(refused(
                    takes,
                    format!("--to, {to}, must come after --from, {from}"),
                ));
            }
            let count = (to - from) * fps;
            if count > MOST_FRAMES as f64 {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "{} s at {fps} frames a second are {} frames, past the {MOST_FRAMES} one export draws",
                        to - from,
                        count.ceil()
                    ),
                    "export a shorter time, or fewer frames a second, in parts with --from and --to",
                ));
            }
            let clock = words
                .value("clock")
                .map(|name| id("clock", name))
                .transpose()?;
            let video = match words.value("video") {
                Some(path) => {
                    let path = file(path, "the video")?;
                    let ffmpeg = found("ffmpeg", env).ok_or_else(|| {
                        Failure::new(
                            Code::BadArguments,
                            "--video puts the frames together with `ffmpeg`, which is on no folder of PATH",
                            "install ffmpeg, or leave out --video and put the frames together with a tool of your own",
                        )
                    })?;
                    Some((path, ffmpeg))
                }
                None => None,
            };
            Drawn::Frames {
                fps,
                from,
                to,
                clock,
                video,
            }
        }
    };
    Ok(Asked {
        board,
        folder,
        item,
        size,
        named,
        drawn,
    })
}

/// `word` as a finite number; none when it is no such number.
fn number(word: &str) -> Option<f64> {
    word.parse::<f64>().ok().filter(|number| number.is_finite())
}

/// `path` as an absolute path; [`Code::Io`] naming `what` when it cannot be made one.
fn absolute(path: &str, what: &str) -> Result<PathBuf, Failure> {
    std::path::absolute(path).map_err(|error| {
        Failure::new(
            Code::Io,
            format!("{what}, `{path}`, is no path: {error}"),
            "a relative path starts in the directory the command runs in",
        )
    })
}

/// `path`, the file a PDF or a video goes to, `what`, as an absolute path, once a file can be written there: its folder
/// is there, and it is no folder itself.
fn file(path: &str, what: &str) -> Result<PathBuf, Failure> {
    let absolute = absolute(path, what)?;
    let cannot = |why: &str| {
        Failure::new(
            Code::Io,
            format!("cannot write {what} to `{path}`: {why}"),
            "name a file in a folder that is there; a relative path starts in the directory the command runs in",
        )
    };
    if path.ends_with(std::path::MAIN_SEPARATOR) || absolute.is_dir() {
        return Err(cannot("it names a folder"));
    }
    if !absolute.parent().is_some_and(Path::is_dir) {
        return Err(cannot("its folder is not there"));
    }
    Ok(absolute)
}

/// The program `name` in a folder of the `PATH` that `env` gives, as an absolute path; none when no folder holds it.
fn found(name: &str, env: &Env) -> Option<PathBuf> {
    let path = env.var("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

/// The name of picture `number` of `count`, from 1: `what-` and the number with at least `digits` digits, and as many as
/// `count` has, so that the names sort as the pictures go.
fn numbered(what: &str, digits: usize, number: usize, count: usize) -> String {
    let width = digits.max(count.to_string().len());
    format!("{what}-{number:0width$}.png")
}

/// How many frames from `from` to before `to` seconds at `fps` a second: one at `from`, then one each 1/fps seconds,
/// so that the frames of a whole number of seconds are that many times `fps`; at least one.
fn frame_count(fps: f64, from: f64, to: f64) -> usize {
    // Less a hair, so that 10 seconds at 30 a second are 300 frames, not 301 for a rounding above 300.
    (((to - from) * fps - 1e-9).ceil().max(1.0)) as usize
}

/// A page of `size` points at `scale` pixels a point, each side within the sides a snapshot may have, kept in
/// proportion when the larger would pass them.
fn scaled(size: [f64; 2], scale: f64) -> Size {
    let [width, height] = size.map(|side| side * scale);
    let shrink = (f64::from(Size::MAX) / width.max(height)).min(1.0);
    let side = |side: f64| {
        (side * shrink)
            .round()
            .clamp(f64::from(Size::MIN), f64::from(Size::MAX)) as u32
    };
    Size {
        width: side(width),
        height: side(height),
    }
}

/// The `pages` node a deck's pages are exported from, with the name of the value it turns on: the one the full view
/// shows, which gives the size of its page ([`Node::sized_pages`]), or else the first in the layout, depth first.
fn pages_node(board: &Board) -> Result<(&Node, Id), Failure> {
    fn first(node: &Node) -> Option<&Node> {
        if matches!(node.part, Part::Pages { .. }) {
            return Some(node);
        }
        node.children().iter().find_map(first)
    }
    let node = board
        .layout
        .as_ref()
        .and_then(|layout| layout.sized_pages().or_else(|| first(layout)))
        .ok_or_else(|| {
            Failure::new(
                Code::BadArguments,
                format!(
                    "board `{}` has no `pages` node in its layout, so it has no pages to export",
                    board.board
                ),
                "--pages exports a deck, such as `canvas slides` writes; export an animation with --frames <fps>, or \
                 take one picture with `canvas snapshot`",
            )
        })?;
    let Part::Pages { page, .. } = &node.part else {
        unreachable!("a pages node");
    };
    Ok((node, page.clone()))
}

/// The board's one clock, which frames are drawn at when no `--clock` names one; [`Code::BadArguments`] for a board
/// of none or of several.
fn one_clock(name: &Id, board: &Board) -> Result<Id, Failure> {
    let clocks: Vec<&Id> = board.clocks.0.iter().map(|(clock, _)| clock).collect();
    match clocks[..] {
        [clock] => Ok(clock.clone()),
        [] => Err(Failure::new(
            Code::BadArguments,
            format!("board `{name}` declares no clock, so it has no frames to export"),
            "--frames exports an animation, a board whose document declares a clock; export a deck with --pages, or \
             take one picture with `canvas snapshot`",
        )),
        _ => Err(Failure::new(
            Code::BadArguments,
            format!(
                "board `{name}` declares {} clocks, `{}`, and --frames does not say which to draw at",
                clocks.len(),
                clocks
                    .iter()
                    .map(|clock| clock.as_str())
                    .collect::<Vec<_>>()
                    .join("`, `")
            ),
            format!("name the clock, such as --clock {}", clocks[0]),
        )),
    }
}

/// `result`, the canvas's answer to `command`, as `T`; a bug when it does not read as one.
fn read_answer<T: serde::de::DeserializeOwned>(command: &str, result: Value) -> Result<T, Failure> {
    serde_json::from_value(result).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the canvas's answer to `{command}` does not read: {error}"),
            "this is a bug in the canvas or in this command line: report it with the command",
        )
    })
}

/// Puts the `count` frames in `folder` together as the video `out` at `fps` a second, with the `ffmpeg` at `ffmpeg`:
/// its format from the file's ending; yuv420p, which players take, with each side made even, as it needs, but for a
/// GIF, which has a palette of its own.
fn put_together(
    ffmpeg: &Path,
    fps: f64,
    folder: &Path,
    count: usize,
    out: &Path,
) -> Result<(), Failure> {
    let pattern = folder.join(format!("frame-%0{}d.png", 5.max(count.to_string().len())));
    let gif = out
        .extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("gif"));
    let mut command = Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-y", "-framerate"])
        .arg(fps.to_string())
        .args(["-start_number", "1", "-i"])
        .arg(&pattern)
        .arg("-frames:v")
        .arg(count.to_string());
    if !gif {
        command.args([
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
    let output = command.arg(out).output().map_err(|error| {
        Failure::new(
            Code::Io,
            format!("could not run {}: {error}", ffmpeg.display()),
            "check that ffmpeg runs; the frames are in the folder already",
        )
    })?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let last: Vec<&str> = said.lines().rev().take(3).collect();
        return Err(Failure::new(
            Code::Io,
            format!(
                "ffmpeg could not make {}: {}",
                out.display(),
                last.into_iter().rev().collect::<Vec<_>>().join(" / ")
            ),
            "try another ending, such as .mp4 or .webm; the frames are in the folder already",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;
    use symbios_canvas_protocol::{Answer, Bytes, describe};

    use super::*;
    use crate::client::tests::TestDir;
    use crate::known::tests::{canvas_by_command, described};
    use crate::{Output, run};

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The surroundings of a command line for session `s1` on the canvas at `socket`, with `PATH` the folder `path`.
    fn env(socket: &Path, path: &Path) -> Env {
        Env::new(
            [
                ("CANVAS_SOCKET", socket.as_os_str().to_owned()),
                ("CANVAS_SESSION", "s1".into()),
                ("PATH", path.as_os_str().to_owned()),
            ],
            None,
        )
    }

    fn failure(output: &Output) -> Failure {
        match output.answer() {
            Answer::Failed(failure) => failure.clone(),
            Answer::Done(done) => panic!("it worked: {done}"),
        }
    }

    fn done(output: &Output) -> Value {
        match output.answer() {
            Answer::Done(done) => done.clone(),
            Answer::Failed(failure) => panic!("it failed: {failure:?}"),
        }
    }

    /// The PNG of one pixel, 8-bit RGB, as the canvas writes a snapshot: its rows are not read here.
    fn png() -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        for (kind, body) in [
            (b"IHDR", vec![0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]),
            (b"IDAT", b"rows".to_vec()),
            (b"IEND", Vec::new()),
        ] {
            bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(&body);
            bytes.extend_from_slice(&[0; 4]);
        }
        bytes
    }

    /// The canvas's answer to a snapshot of revision `revision`.
    fn taken(revision: u64) -> String {
        serde_json::to_string(&Answer::done(SnapshotTaken {
            png: Bytes(png()),
            width: 1920,
            height: 1080,
            revision,
            drawn_at: None,
            moments: Some(1),
            frames: Vec::new(),
        }))
        .unwrap()
    }

    #[test]
    fn what_cannot_be_exported_is_refused_before_the_canvas_is_asked() {
        let dir = TestDir::new("export-refused");
        let (socket, out) = (dir.join("none.sock"), dir.join("out"));
        let out = out.to_str().unwrap();
        let file = dir.join("a-file");
        fs::write(&file, b"").unwrap();
        let env = env(&socket, &dir);
        let refused = |line: &[&str]| failure(&run(&words(line), &env));

        for (line, said) in [
            (vec!["export", "talk", "--out", out], "either the pages"),
            (
                vec!["export", "talk", "--out", out, "--pages", "--frames", "30"],
                "either the pages",
            ),
            (
                vec!["export", "talk", "--out", out, "--pages", "--to", "4"],
                "--to goes with --frames only",
            ),
            (
                vec![
                    "export", "talk", "--out", out, "--frames", "30", "--to", "4", "--pdf", "a.pdf",
                ],
                "--pdf goes with --pages only",
            ),
            (
                vec!["export", "spin", "--out", out, "--frames", "30"],
                "needs --to",
            ),
            (
                vec!["export", "spin", "--out", out, "--frames", "0", "--to", "4"],
                "more than 0",
            ),
            (
                vec![
                    "export", "spin", "--out", out, "--frames", "121", "--to", "4",
                ],
                "at most 120",
            ),
            (
                vec![
                    "export", "spin", "--out", out, "--frames", "30", "--to", "x",
                ],
                "seconds, not `x`",
            ),
            (
                vec![
                    "export", "spin", "--out", out, "--frames", "30", "--from", "4", "--to", "2",
                ],
                "must come after --from",
            ),
            (
                vec![
                    "export", "spin", "--out", out, "--frames", "30", "--to", "121",
                ],
                "past the 3600",
            ),
            (
                vec![
                    "export", "spin", "--out", out, "--frames", "30", "--to", "4", "--video",
                    "spin.mp4",
                ],
                "`ffmpeg`",
            ),
            (vec!["export", "talk", "--pages"], "needs --out"),
            (
                vec!["export", "talk", "--pages", "--out", file.to_str().unwrap()],
                "is a file",
            ),
            (
                vec![
                    "export",
                    "talk",
                    "--pages",
                    "--out",
                    out,
                    "--pdf",
                    dir.join("no/a.pdf").to_str().unwrap(),
                ],
                "its folder is not there",
            ),
        ] {
            let failure = refused(&line);
            assert!(failure.message.contains(said), "{line:?}: {failure:?}");
        }
        assert_eq!(
            refused(&[
                "export", "spin", "--out", out, "--frames", "30", "--to", "121"
            ])
            .code,
            Code::TooLarge
        );
        // Nothing was made: the folder comes only once everything given was read.
        assert!(!dir.join("out").exists());
    }

    #[test]
    fn a_deck_is_drawn_a_page_at_a_time_whole_and_alone_and_put_together_as_a_pdf() {
        let dir = TestDir::new("export-pages");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 5, |call| {
            match call["request"]["command"].as_str().unwrap() {
                "board_get" => json!({"ok": true, "result": {
                    "board": "talk", "session": "s1", "title": "The talk", "revision": 4, "items": [],
                    "layout": {"column": [
                        {"row": [{"item": "back"}, {"item": "next"}]},
                        {"pages": [{"item": "p0-0"}, {"item": "p1-0"}, {"item": "p2-0"}], "page": "slide",
                         "id": "deck", "size": [1280, 720]}
                    ]},
                    "state": {"slide": 0}
                }})
                .to_string(),
                "describe" => described(&describe::description()),
                "snapshot" => taken(4),
                other => panic!("the command line sent `{other}`"),
            }
        });
        let out = dir.join("talk");
        let pdf = dir.join("talk.pdf");
        let exported = run(
            &words(&[
                "export",
                "talk",
                "--pages",
                "--out",
                out.to_str().unwrap(),
                "--pdf",
                pdf.to_str().unwrap(),
            ]),
            &env(&socket, &dir),
        );
        let calls = canvas.join().unwrap();

        let answer = done(&exported);
        assert_eq!(answer["pages"], 3);
        assert_eq!(answer["revision"], 4);
        assert_eq!(
            answer["files"],
            json!({"count": 3, "first": "page-001.png", "last": "page-003.png"})
        );
        assert_eq!(answer["size"], json!([1920, 1080]));
        assert_eq!(answer["pdf"], pdf.to_str().unwrap());
        assert!(answer.get("changed").is_none());
        for name in ["page-001.png", "page-002.png", "page-003.png"] {
            assert_eq!(fs::read(out.join(name)).unwrap(), png(), "{name}");
        }
        assert!(fs::read(&pdf).unwrap().starts_with(b"%PDF-1.4\n"));

        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        // The first picture finds out whether the canvas can draw a page alone; the others are sent as they are.
        assert_eq!(
            commands,
            ["board_get", "describe", "snapshot", "snapshot", "snapshot"]
        );
        let pictures: Vec<&Value> = calls[2..].iter().map(|call| &call["request"]).collect();
        for (page, picture) in pictures.iter().enumerate() {
            // A deck of `canvas slides`: each page with every build it may have shown.
            assert_eq!(
                picture["moments"],
                json!([{"state": {"slide": page as f64 + 0.5}}]),
                "page {page}"
            );
            assert_eq!(picture["full"], true);
            assert_eq!(picture["size"], json!({"width": 1920, "height": 1080}));
        }
    }

    #[test]
    fn an_animation_is_drawn_a_frame_each_step_at_the_clocks_position_for_its_time() {
        let dir = TestDir::new("export-frames");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 6, |call| {
            let request = &call["request"];
            match request["command"].as_str().unwrap() {
                "board_get" => json!({"ok": true, "result": {
                    "board": "spin", "session": "s1", "title": "Spin", "revision": 2, "items": [],
                    "state": {"bpm": 60}, "clocks": {"turn": {"tempo": {"value": "bpm"}}}
                }})
                .to_string(),
                "state_get" => json!({"ok": true, "result": {"board": "spin", "state": {"bpm": 60},
                    "clocks": {"turn": {"playing": false, "position": 3, "tempo": 60}}}})
                .to_string(),
                // The board changes after the second frame.
                "snapshot" if request["moments"][0]["clocks"]["turn"].as_f64().unwrap() >= 1.0 => {
                    taken(3)
                }
                "snapshot" => taken(2),
                other => panic!("the command line sent `{other}`"),
            }
        });
        let out = dir.join("frames");
        let exported = run(
            &words(&[
                "export",
                "spin",
                "--frames",
                "4",
                "--to",
                "1",
                "--out",
                out.to_str().unwrap(),
                "--state",
                "bpm=120",
                "--item",
                "view",
            ]),
            &env(&socket, &dir),
        );
        let calls = canvas.join().unwrap();

        let answer = done(&exported);
        assert_eq!(answer["frames"], 4);
        assert_eq!(answer["clock"], "turn");
        // The tempo the values in place give: `--state bpm=120`, not the 60 the board has now.
        assert_eq!(answer["tempo"], 120.0);
        assert_eq!(answer["beats"], json!([0.0, 1.5]));
        assert_eq!(
            answer["files"],
            json!({"count": 4, "first": "frame-00001.png", "last": "frame-00004.png"})
        );
        assert_eq!(
            answer["changed"],
            json!({"revision": 3, "from": "frame-00003.png"})
        );
        let positions: Vec<f64> = calls[2..]
            .iter()
            .map(|call| {
                assert_eq!(call["request"]["item"], "view");
                assert_eq!(call["request"]["moments"][0]["state"], json!({"bpm": 120}));
                assert!(call["request"].get("full").is_none());
                call["request"]["moments"][0]["clocks"]["turn"]
                    .as_f64()
                    .unwrap()
            })
            .collect();
        assert_eq!(positions, [0.0, 0.5, 1.0, 1.5]);
    }

    #[test]
    fn a_board_without_pages_or_a_clock_says_what_it_can_be_exported_as() {
        let dir = TestDir::new("export-none");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 3, |call| {
            match call["request"]["command"].as_str().unwrap() {
                "board_get" => json!({"ok": true, "result": {
                    "board": "plan", "session": "s1", "title": "Plan", "revision": 1, "items": []
                }})
                .to_string(),
                "state_get" => {
                    json!({"ok": true, "result": {"board": "plan", "state": {}}}).to_string()
                }
                other => panic!("the command line sent `{other}`"),
            }
        });
        let out = dir.join("out");
        let out = out.to_str().unwrap();
        let env = env(&socket, &dir);
        let pages = failure(&run(
            &words(&["export", "plan", "--pages", "--out", out]),
            &env,
        ));
        let frames = failure(&run(
            &words(&[
                "export", "plan", "--frames", "30", "--to", "2", "--out", out,
            ]),
            &env,
        ));
        canvas.join().unwrap();

        assert!(pages.message.contains("no `pages` node"), "{pages:?}");
        assert!(pages.hint.contains("--frames"), "{pages:?}");
        assert!(frames.message.contains("declares no clock"), "{frames:?}");
        assert!(frames.hint.contains("--pages"), "{frames:?}");
    }

    #[test]
    fn frames_are_put_together_by_ffmpeg_at_their_rate_counted_and_even_sided() {
        let dir = TestDir::new("export-ffmpeg");
        let ffmpeg = dir.join("ffmpeg");
        let said = dir.join("said");
        fs::write(
            &ffmpeg,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", said.display()),
        )
        .unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        let env = env(&dir.join("none.sock"), &dir);
        assert_eq!(found("ffmpeg", &env), Some(ffmpeg.clone()));

        put_together(&ffmpeg, 30.0, &dir, 300, &dir.join("spin.mp4")).unwrap();
        let args = fs::read_to_string(&said).unwrap();
        let args: Vec<&str> = args.lines().collect();
        let pattern = dir.join("frame-%05d.png");
        let mp4 = dir.join("spin.mp4");
        assert_eq!(
            args,
            [
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-framerate",
                "30",
                "-start_number",
                "1",
                "-i",
                pattern.to_str().unwrap(),
                "-frames:v",
                "300",
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                "-pix_fmt",
                "yuv420p",
                mp4.to_str().unwrap(),
            ]
        );
        put_together(&ffmpeg, 12.5, &dir, 10, &dir.join("spin.GIF")).unwrap();
        let gif = fs::read_to_string(&said).unwrap();
        assert!(!gif.contains("yuv420p") && gif.contains("12.5"), "{gif}");

        fs::write(&ffmpeg, "#!/bin/sh\necho 'Unknown encoder' >&2\nexit 1\n").unwrap();
        let failed = put_together(&ffmpeg, 30.0, &dir, 3, &dir.join("spin.xyz")).unwrap_err();
        assert!(failed.message.contains("Unknown encoder"), "{failed:?}");
    }

    #[test]
    fn pictures_are_numbered_to_sort_and_a_page_is_scaled_within_the_largest_picture() {
        assert_eq!(numbered("page", 3, 7, 12), "page-007.png");
        assert_eq!(numbered("page", 3, 7, 1200), "page-0007.png");
        assert_eq!(numbered("frame", 5, 300, 300), "frame-00300.png");
        assert_eq!(frame_count(30.0, 0.0, 10.0), 300);
        assert_eq!(frame_count(30.0, 0.0, 0.01), 1);
        assert_eq!(frame_count(29.97, 2.0, 3.0), 30);
        assert_eq!(
            scaled([1280.0, 720.0], PAGE_SCALE),
            Size {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(
            scaled([400.0, 4000.0], PAGE_SCALE),
            Size {
                width: 410,
                height: 4096
            }
        );
    }
}
