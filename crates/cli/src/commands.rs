//! The commands: what each one runs, and what it prints.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use symbios_canvas_protocol::{
    Answer, By, Bytes, Call, Code, Content, ContentGot, ContentHash, ContentHasher, ContentKept,
    ContentLacking, ContentPartKept, ContentRead, Failure, Id, Item, Kind, Listening, LookTaken,
    MAX_CONTENT_BYTES, MAX_EVENTS_PAGE, MAX_MOMENTS, MAX_NOTE_BYTES, MAX_SAY_BYTES,
    MAX_SMALL_LINE_BYTES, MAX_STATE_TEXT_BYTES, MAX_WAIT_SECS, Moment, NotePlace, PROTOCOL_VERSION,
    Problem, Request, Size, SnapshotSaved, SnapshotTaken, Span, State, StateRead, StateType,
    StateValue, Transport, check_label, check_moments, check_note, check_say, socket_path,
};

use crate::Env;
use crate::client::{self, Refusal, Reply};
use crate::document::Document;
use crate::kit::{Kit, Wait, Written, ask, chart, chat, code, compare, diff, guitar, show, slides};
use crate::known::{self, Described};
use crate::words::{Takes, Words, id, refused};
use crate::{content, document, export, launch, scripts};

/// What a command prints: one JSON object, and whether the command worked, which the exit code follows.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// An answer of the command line's own.
    Made(Answer),
    /// A line printed as it is: the canvas's answer as it came, so that whatever a canvas of another build says is
    /// passed on whole; or one the command line wrote in an order of its own, such as a board's document (canvas #93).
    Passed(Reply),
}

impl Output {
    /// Whether the command worked.
    pub fn is_ok(&self) -> bool {
        match self {
            Self::Made(answer) => answer.is_ok(),
            Self::Passed(reply) => reply.answer.is_ok(),
        }
    }

    /// The line to print, without its newline.
    pub fn line(&self) -> Result<String, serde_json::Error> {
        match self {
            Self::Made(answer) => serde_json::to_string(answer),
            Self::Passed(reply) => Ok(reply.line.clone()),
        }
    }

    /// The answer, as it reads.
    pub fn answer(&self) -> &Answer {
        match self {
            Self::Made(answer) => answer,
            Self::Passed(reply) => &reply.answer,
        }
    }
}

impl From<Refusal> for Output {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Made(failure) => Self::Made(Answer::Failed(failure)),
            Refusal::Passed { line, failure } => Self::Passed(Reply {
                line,
                answer: Answer::Failed(failure),
            }),
        }
    }
}

impl From<Result<Value, Refusal>> for Output {
    fn from(result: Result<Value, Refusal>) -> Self {
        match result {
            Ok(value) => Self::Made(Answer::Done(value)),
            Err(refusal) => refusal.into(),
        }
    }
}

impl From<Result<Reply, Failure>> for Output {
    fn from(result: Result<Reply, Failure>) -> Self {
        match result {
            Ok(reply) => Self::Passed(reply),
            Err(failure) => Self::Made(Answer::Failed(failure)),
        }
    }
}

/// What a command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Help,
    Start,
    Status,
    Stop,
    Restart,
    Kit(Kit),
    Board(OnBoard),
    Apply,
    Patch,
    Item(OnItem),
    Layout,
    State(OnState),
    Clock,
    Content(OnContent),
    Snapshot,
    Look,
    Export,
    Events,
    Wait,
    Watch,
    Note(OnNote),
    Say,
    Working,
    Kinds,
    Quiz,
    Mcp,
}

/// What a note command does with the notes of one of the session's boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnNote {
    Add,
    List,
    Remove,
}

/// What a state command does with the state of one of the session's boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnState {
    Get,
    Set,
}

/// What a content command does with the canvas's store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnContent {
    Put,
    Has,
    Get,
}

/// What an item command does with an item on one of the session's boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnItem {
    Put,
    Remove,
}

/// What a board command does with the session's boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnBoard {
    New,
    List,
    Get,
    Remove,
    Show,
}

/// One command: what it takes, what it does and an example of it, as `canvas help` says, and what it runs.
struct Command {
    takes: Takes,
    does: &'static str,
    /// A whole command line, as a shell takes it; a test reads each through the command's own words.
    example: &'static str,
    runs: Runs,
}

/// The option every board command takes: the agent session it acts for.
pub(crate) const SESSION: &str = "session";

/// The option of a command that changes a board which asks for a picture of the board once it is changed, written
/// to the file it names, in the same command ([`Look`]).
pub(crate) const SNAPSHOT: &str = "snapshot";

/// The commands this build has, in the order `canvas help` lists them.
static COMMANDS: [Command; 48] = [
    Command {
        takes: Takes {
            name: "help",
            usage: "canvas help [<command>] [--all]",
            arguments: &["[<command>...]"],
            values: &[],
            flags: &["all"],
            repeats: &[],
        },
        does: "print the commands this canvas has, as JSON: an index of every command's usage and example; with a \
               command, such as `canvas help board apply`, what it does in full; with a group of commands, such as \
               `canvas help board`, the index of those; and with --all, every command's whole text. `-h` or \
               `--help` after a command prints what it does. With no command, and with --all, it also lists the \
               kit, as `kit`: its directory `dir`, and as `scripts` each executable `canvas-<name>` in it, which \
               runs as `canvas <name>` when no command has the name, with the line it prints for `--describe` as \
               `does`, or with why it has none or does not run as `problem`; `canvas help <name>` gives one script \
               (docs/agent/kit.md)",
        example: "canvas help board apply",
        runs: Runs::Help,
    },
    Command {
        takes: Takes {
            name: "start",
            usage: "canvas start",
            arguments: &[],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "start the canvas when none runs, and print its status, with `started` and, when this command started \
               it, its `log`; a canvas that runs already is left as it is",
        example: "canvas start",
        runs: Runs::Start,
    },
    Command {
        takes: Takes {
            name: "status",
            usage: "canvas status",
            arguments: &[],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "print the running canvas's versions, uptime, sessions, boards, watches and process id; how each session \
               listens: its watches, its waiting `events` calls, the newest event its agent was given and when it \
               last looked; and in `window`, null without one, what the window knows of whether the person is \
               there: whether it has the keyboard focus, whether the person can see it, when they last used it, \
               the board in front, and since 0.1.0 in `full` the board the full view shows, null while the window \
               shows its tabs (`canvas board show --full`)",
        example: "canvas status",
        runs: Runs::Status,
    },
    Command {
        takes: Takes {
            name: "stop",
            usage: "canvas stop",
            arguments: &[],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "end the running canvas, whose boards stay on disk, and wait until it has ended",
        example: "canvas stop",
        runs: Runs::Stop,
    },
    Command {
        takes: Takes {
            name: "restart",
            usage: "canvas restart",
            arguments: &[],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "stop the running canvas, whatever its build, and start the one beside this command line; the \
               person sees the window close and open again",
        example: "canvas restart",
        runs: Runs::Restart,
    },
    Command {
        takes: show::TAKES,
        does: show::DOES,
        example: show::EXAMPLE,
        runs: Runs::Kit(Kit::Show),
    },
    Command {
        takes: ask::TAKES,
        does: ask::DOES,
        example: ask::EXAMPLE,
        runs: Runs::Kit(Kit::Ask),
    },
    Command {
        takes: code::TAKES,
        does: code::DOES,
        example: code::EXAMPLE,
        runs: Runs::Kit(Kit::Code),
    },
    Command {
        takes: diff::TAKES,
        does: diff::DOES,
        example: diff::EXAMPLE,
        runs: Runs::Kit(Kit::Diff),
    },
    Command {
        takes: chat::TAKES,
        does: chat::DOES,
        example: chat::EXAMPLE,
        runs: Runs::Kit(Kit::Chat),
    },
    Command {
        takes: chart::TAKES,
        does: chart::DOES,
        example: chart::EXAMPLE,
        runs: Runs::Kit(Kit::Chart),
    },
    Command {
        takes: slides::TAKES,
        does: slides::DOES,
        example: slides::EXAMPLE,
        runs: Runs::Kit(Kit::Slides),
    },
    Command {
        takes: compare::TAKES,
        does: compare::DOES,
        example: compare::EXAMPLE,
        runs: Runs::Kit(Kit::Compare),
    },
    Command {
        takes: guitar::CHORD_TAKES,
        does: guitar::CHORD_DOES,
        example: guitar::CHORD_EXAMPLE,
        runs: Runs::Kit(Kit::GuitarChord),
    },
    Command {
        takes: guitar::SCALE_TAKES,
        does: guitar::SCALE_DOES,
        example: guitar::SCALE_EXAMPLE,
        runs: Runs::Kit(Kit::GuitarScale),
    },
    Command {
        takes: guitar::CIRCLE_TAKES,
        does: guitar::CIRCLE_DOES,
        example: guitar::CIRCLE_EXAMPLE,
        runs: Runs::Kit(Kit::GuitarCircle),
    },
    Command {
        takes: guitar::PROGRESSION_TAKES,
        does: guitar::PROGRESSION_DOES,
        example: guitar::PROGRESSION_EXAMPLE,
        runs: Runs::Kit(Kit::GuitarProgression),
    },
    Command {
        takes: guitar::METRONOME_TAKES,
        does: guitar::METRONOME_DOES,
        example: guitar::METRONOME_EXAMPLE,
        runs: Runs::Kit(Kit::GuitarMetronome),
    },
    Command {
        takes: guitar::QUIZ_TAKES,
        does: guitar::QUIZ_DOES,
        example: guitar::QUIZ_EXAMPLE,
        runs: Runs::Quiz,
    },
    Command {
        takes: Takes {
            name: "board new",
            usage: "canvas board new <board> --title <title> [--session <session>]",
            arguments: &["<board>"],
            values: &["title", SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "make a board for the session, or give the session's board of that id a new title",
        example: "canvas board new plan --title \"The plan\"",
        runs: Runs::Board(OnBoard::New),
    },
    Command {
        takes: Takes {
            name: "board apply",
            usage: "canvas board apply <board> (--file <path> | --stdin) [--show] [--reset-state] [--transient] \
                    [--snapshot <path>] [--session <session>]",
            arguments: &["<board>"],
            values: &["file", SNAPSHOT, SESSION],
            flags: &["stdin", "show", "reset-state", "transient"],
            repeats: &[],
        },
        does: "make one of the session's boards what a document says, in one call: the JSON {\"title\": ..., \
               \"items\": [<item>, ...], \"layout\": <node>, \"state\": {\"<name>\": <value>, ...}, \"keys\": {...}, \
               \"when\": [...], \"clocks\": {...}}, read from a file or stdin, each part optional. An item is as `item_put` carries it, \
               such as {\"id\": \"intro\", \"caption\": \"...\", \"content\": {\"kind\": \"markdown\", \"markdown\": \
               \"...\"}}, and its content may name a file in place of its own field, such as {\"kind\": \"image\", \
               \"file\": \"figure.png\", \"alt\": \"...\"}, read as `item put --file` reads it, a relative path from \
               the directory the command runs in; `canvas kinds <kind>` gives a kind's fields, and `layout set` a \
               layout's. An item may give \"mark\": true, which frames it for the person to see which one is meant, \
               and an image \"marks\", at most 100 regions of it in its pixels, each {\"at\": [x, y], \"size\": [w, \
               h], \"label\": \"...\"}, a rectangle, or a ring round `at` without `size`, drawn over it with its \
               words. A board the session lacks is made, the items the document does not name are removed, and a board \
               without a title takes its id. `state` declares the names of the board's state, each with its starting \
               value, a number, true or false, or a string, whose type the name keeps: a name the board has a value of \
               that type for keeps its value, a new one starts from its starting value, and a name not declared goes; \
               with --reset-state every value starts again from its starting value. `state get` and `state set` read \
               and set the values. A board acts by itself through actions, run in their order, each one of {\"set\": \
               {\"<name>\": <value>, ...}}, {\"toggle\": \"<name>\"}, {\"step\": \"<name>\", \"by\": 1, \"min\": 0, \
               \"max\": 2, \"wrap\": true} and {\"send\": \"<what>\", \"values\": [\"<name>\", ...]}, which records a \
               `send` event for the agent: an item's \"do\" runs as the person presses a button, presses Enter in a \
               field (Ctrl+Enter in one of several lines) or clicks a text, a Markdown, an image, a table, a styled \
               text or a code view, and a \
               button with \"do\" records no press and may leave out `value`; `keys` binds keys, named as egui names \
               them, with Ctrl+ or Shift+, to actions, such as {\"ArrowRight\": [{\"step\": \"slide\", \"max\": 2}]}; \
               and `when`, such as [{\"changes\": \"slide\", \"do\": [{\"send\": \"turned\", \"values\": \
               [\"slide\"]}]}], runs actions as a value changes, whoever changed it, though never for a change a \
               `when` made. An item's \"live\", beside its content, gives properties worked out from the values each \
               time it is drawn: \"shown\" (any item, true or false; one not shown takes no room), \"title\" and \
               \"caption\" (any item), \"mark\" (any item, true or false; it frames the item while true), \"enabled\" \
               (a control, true or false; one not enabled is greyed and takes no input), \"label\" (a control), \
               \"text\" (a text) and \"markdown\" (a Markdown), and a layout's node may give \"live\": {\"shown\": \
               ...}. Each is an expression: a literal, {\"value\": \"<name>\"}, or one operator over a list, such as \
               {\"label\": {\"format\": [\"Count: {}\", {\"value\": \"count\"}]}, \"enabled\": {\"ne\": [{\"value\": \
               \"name\"}, \"\"]}}; a `set` may give one in a value's place, such as {\"set\": {\"count\": {\"add\": \
               [{\"value\": \"count\"}, 2]}}}. Each expression is checked against the state's names and types, at most \
               256 nodes and 16 deep. `canvas kinds actions`, `canvas kinds triggers`, `canvas kinds key_names` and \
               `canvas kinds operators` list the actions, what runs them, the key names and the operators, and \
               `canvas kinds live` the live properties every kind has. Since 0.1.0, \"clocks\" declares at most 16 clocks, the board's \
               own time, each by its name, such as {\"song\": {\"tempo\": 90, \"loop\": [0, 16], \"cues\": \
               [{\"every\": 1, \"do\": [{\"send\": \"beat\"}]}]}}: a tempo in beats a minute, 60 when not \
               given, or an expression of the state; a loop; and cues, which run actions as the running clock passes \
               them, by `clock`. A clock stands at 0, paused, until {\"clock\": \"<name>\", \"transport\": \
               \"play\"} (or \"pause\", \"toggle\", and \"seek\": <beats>), an action, `canvas clock`, or a \
               \"transport\" control moves it; {\"clock\": \"<name>\"} and {\"playing\": \"<name>\"} read it \
               in an expression, and `state get` tells where each stands. Since 0.1.0 as well, \"tracks\" moves \
               properties with a clock, at most 256, each {\"clock\": \"song\", \"item\": \"bars\", \"shape\": \
               \"playhead\", \"property\": \"move\", \"keys\": [[0, [0, 0]], [16, [640, 0]]]}, with \"node\" for a \
               layout node's `shown` or a pages node's `page`, and \"ease\": step, linear, in, out or in_out; and \
               \"transitions\" eases a property as it changes, such as {\"node\": \"deck\", \"property\": \"page\", \
               \"secs\": 0.4}, which slides the page, or an item's or a node's `shown`, which fades; `canvas kinds \
               targets` lists each target's properties. A file is sent only when the canvas's store lacks it, \
               so the same document again sends no file, makes no revision and leaves the values as they are. A \
               document with problems changes nothing: the failure, `bad_document`, lists each with its place. \
               With --show, the board's tab comes to the front inside the canvas in the same call, as `board show` \
               brings it. With --snapshot <path>, the board is drawn once it is applied, as `canvas snapshot` draws \
               it, and the answer adds `snapshot`: what `canvas snapshot` prints, which says why when there is no picture; the board \
               stays applied either way. With --transient, the revision is a refresh, not history, for a board \
               kept live: the board's next revision takes its place on disk, so that its history holds what was \
               authored",
        example: "canvas board apply review --file review.json --show --snapshot review.png",
        runs: Runs::Apply,
    },
    Command {
        takes: Takes {
            name: "board patch",
            usage: "canvas board patch <board> (--file <path> | --stdin) [--show] [--transient] [--snapshot <path>] \
                    [--session <session>]",
            arguments: &["<board>"],
            values: &["file", SNAPSHOT, SESSION],
            flags: &["stdin", "show", "transient"],
            repeats: &[],
        },
        does: "change one of the session's boards by a list of small changes, in one call: the JSON [<change>, ...], \
               read from a file or stdin, each change an object of one key, applied in their order, together or not at \
               all, as one revision. {\"put\": <item>} puts an item as `board apply` reads one, its content naming a \
               file if it likes; {\"remove\": \"<item>\"} removes one; {\"set\": {\"item\": \"<item>\", \"caption\": \
               \"...\"}} gives an item on the board a new `title`, `caption` or `mark`, true or false, or, for an \
               image, `alt` or `marks`, null taking one away; {\"layout\": <node>} sets the layout, null the default; \
               {\"title\": \"...\"} sets the board's title; {\"state\": {\"<name>\": <value>, ...}} declares names of \
               the board's state with their starting values as `board apply` does, null declaring a name no more. Each \
               change meets the board as those before it left it. A file is sent only when the canvas's store lacks \
               it. A patch that changes nothing makes no revision; one with problems changes nothing: the failure, \
               `bad_document`, lists each at its change. With --show, the board's tab comes to the front inside the \
               canvas in the same call, as `board show` brings it, and with --snapshot <path> the board is drawn to \
               that file once it is patched and the answer adds `snapshot`, as for `board apply`",
        example: "canvas board patch review --file patch.json",
        runs: Runs::Patch,
    },
    Command {
        takes: Takes {
            name: "board list",
            usage: "canvas board list [--all] [--search <words>] [--session <session>]",
            arguments: &[],
            values: &["search", SESSION],
            flags: &["all"],
            repeats: &[],
        },
        does: "list the session's boards, or with --all every board with its session, in the order of their tabs; \
               with --search only those that hold each word, case aside, in their names, titles, items, notes or \
               texts, to pick a desk up",
        example: "canvas board list --all --search \"hair shine\"",
        runs: Runs::Board(OnBoard::List),
    },
    Command {
        takes: Takes {
            name: "board get",
            usage: "canvas board get <board> [--revision <n>] [--document [--out <path>]] [--session <session>]",
            arguments: &["<board>"],
            values: &["revision", "out", SESSION],
            flags: &["document"],
            repeats: &[],
        },
        does: "print one of the session's boards: its title, revision, layout and items, each content the store \
               holds described by its hash, its size and what the canvas read of it rather than carried; with \
               --revision, an older revision of it. With --document, the board as the document `board apply` takes, \
               to edit and apply again: each content the store holds named by its kind and hash, an image's with its \
               `alt`, and a sound, a 3D view, a feed and a control as it was put, without the board's id, revision \
               or sound; applied as it is, it makes no revision. With --out <path> as well, the document is written \
               to that file, one key a line, to edit in place, and the answer is the file's `path` with the board \
               and its `revision`",
        example: "canvas board get plan --document --out plan.json",
        runs: Runs::Board(OnBoard::Get),
    },
    Command {
        takes: Takes {
            name: "board remove",
            usage: "canvas board remove <board> [--session <session>]",
            arguments: &["<board>"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "remove one of the session's boards; removing one that is not there is no failure",
        example: "canvas board remove plan",
        runs: Runs::Board(OnBoard::Remove),
    },
    Command {
        takes: Takes {
            name: "board show",
            usage: "canvas board show <board> [--full | --no-full] [--session <session>]",
            arguments: &["<board>"],
            values: &[SESSION],
            flags: &["full", "no-full"],
            repeats: &[],
        },
        does: "bring the board's tab to the front inside the canvas and mark it, without raising the window over the \
               person's work. Since 0.1.0, --full shows it in the full view as well, and --no-full leaves the full \
               view; without either, the view stays as it is. The full view hides the tab bar and fills the canvas's \
               window with the board: a board whose layout has a `pages` node with a `size`, as `canvas slides` \
               writes one, shows that node's page alone, laid out at its size and scaled to fit the window, \
               letterboxed; any other board shows its page as the window always draws it. The person turns it on \
               with F5 or the \"Full view\" button at the right end of the tab bar, leaves it with Escape or F5, and \
               opens the notes with F6; the zoom keys do nothing while a page is fitted. Another board shown with \
               `board show` while it is on shows in it. A canvas too old for the full view says so, and nothing is \
               sent. The answer adds `full`, whether the window shows the board in the full view now",
        example: "canvas board show talk --full",
        runs: Runs::Board(OnBoard::Show),
    },
    Command {
        takes: Takes {
            name: "item put",
            usage: "canvas item put <board> <item> --kind <kind> (--file <path> | --stdin | --hash <hash>) \
                    [--title <title>] [--caption <caption>] [--alt <alt>] [--transient] [--session <session>]",
            arguments: &["<board>", "<item>"],
            values: &["kind", "file", "hash", "title", "caption", "alt", SESSION],
            flags: &["stdin", "transient"],
            repeats: &[],
        },
        does: "put an item on one of the session's boards, its content read from a file or stdin, or named with \
               --hash as a content the canvas's store holds, which `canvas content put` keeps; a put on an item the \
               board has replaces it in its place. A sound's WAV or OGG file is kept in the store first, and the \
               item names it by its hash, and so is an image past 16 MiB; either holds up to 256 MiB, sent in parts. \
               A scene is read from its JSON, each node's `file`, a GLB or a glTF, \
               kept in the store first with the files beside a glTF that it names, and named by its hash, as `board \
               apply` does. `canvas kinds` lists the kinds, and `canvas kinds <kind>` gives one's fields. With --transient, the revision is a refresh, not \
               history, as `board apply --transient` makes it",
        example: "canvas item put plan intro --kind markdown --file intro.md --title \"Where we are\"",
        runs: Runs::Item(OnItem::Put),
    },
    Command {
        takes: Takes {
            name: "item remove",
            usage: "canvas item remove <board> <item> [--session <session>]",
            arguments: &["<board>", "<item>"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "remove an item from one of the session's boards, and from its layout; removing one that is not \
               there is no failure",
        example: "canvas item remove plan intro",
        runs: Runs::Item(OnItem::Remove),
    },
    Command {
        takes: Takes {
            name: "layout set",
            usage: "canvas layout set <board> (--file <path> | --stdin | --default) [--session <session>]",
            arguments: &["<board>"],
            values: &["file", SESSION],
            flags: &["stdin", "default"],
            repeats: &[],
        },
        does: "arrange the items of one of the session's boards, as JSON read from a file or stdin. A node is \
               {\"row\": [<node>, ...]}, {\"column\": [<node>, ...]} or {\"item\": \"<item>\"}, each with an \
               optional \"weight\", 1 when not given, by which a row's nodes share its width: {\"row\": \
               [{\"item\": \"before\"}, {\"item\": \"after\"}]} is a two-up. {\"pages\": [<node>, ...], \
               \"page\": \"<name>\"} shows one node at a time, the one whose index, from 0, the number <name> of the \
               board's state holds, which the board must declare: setting it turns the page. {\"scroll\": <node>} \
               is a region whose node scrolls inside it; a board whose layout holds one fills the window, and \
               scrolls as a whole only when what it shows is taller; a column there gives the nodes that hold one \
               the height the others leave, and a row gives each of its nodes its height, so {\"column\": [{\"item\": \"head\"}, {\"scroll\": <node>}, {\"item\": \"foot\"}]} is a \
               feed between a header and a footer that stay. {\"layers\": [<node>, ...]} draws its nodes over one \
               another in one place, and a node in it may give \"at\": [x, y] and \"size\": [width, height] in \
               points. Any node may give an \"id\", once in the layout. The items the layout does not name follow \
               below it; `--default` goes back to one column. `canvas kinds layout` lists every key of a node",
        example: "canvas layout set plan --file layout.json",
        runs: Runs::Layout,
    },
    Command {
        takes: Takes {
            name: "state get",
            usage: "canvas state get <board> [<name>...] [--session <session>]",
            arguments: &["<board>", "[<name>...]"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "print the values of the state of one of the session's boards now, every one or those named, each a \
               number, true or false, or text. A board declares the names of its state, each with its starting \
               value, in its document's `state` (`board apply`) or in a patch's `state` change; a name it does not \
               declare is refused, `no_such_state`, with every such name. Values are no revision: `board get` shows \
               the starting values the document declares, and this the values now",
        example: "canvas state get song bpm key",
        runs: Runs::State(OnState::Get),
    },
    Command {
        takes: Takes {
            name: "state set",
            usage: "canvas state set <board> (<name>=<value>... | --file <path> | --stdin) [--session <session>]",
            arguments: &["<board>", "[<name>=<value>...]"],
            values: &["file", SESSION],
            flags: &["stdin"],
            repeats: &[],
        },
        does: "set values of the state of one of the session's boards, together or not at all: as words, each \
               NAME=VALUE, its value read as the type of its name, which the command line asks the canvas for \
               first: a number such as 120 or 0.5, true or false, or text, everything after the first `=` as \
               written; or as the JSON object {\"<name>\": <value>, ...}, read from a file or stdin and sent as \
               typed. Each name must be one the board's document declares, and each value of the type of its \
               starting value; values with a problem change nothing. As words, a name the board does not declare is \
               refused, `no_such_state`, with every such name, by the `state_get` that asks for the types, and the \
               first word that does not read as its name's type, `bad_arguments`, before the values are sent; from \
               a file or stdin the canvas's failure, `bad_document`, lists every problem at its value, such as \
               `values.bpm`. A text holds at most 65,536 bytes, and the \
               board's values at most 1,048,576 bytes of text together. Values are no revision: the board's \
               revision stays, its tab is not marked, and `changed` says whether a value changed",
        example: "canvas state set song bpm=120 key=\"A minor\"",
        runs: Runs::State(OnState::Set),
    },
    Command {
        takes: Takes {
            name: "clock",
            usage: "canvas clock <board> <clock> (play | pause | toggle | seek <beats>) [--session <session>]",
            arguments: &["<board>", "<clock>", "<what>", "[<beats>]"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "play, pause, toggle or seek one of the clocks a board of the session declares in its document's \
               `clocks`, and print where it stands then: `board`, `clock`, `playing`, `position` in beats, and \
               `tempo` in beats a minute, absent while a tempo bound to the board's state has no value or one out of \
               range, which holds the clock. A seek sets the position, in beats, at most 1,000,000 either side of \
               0, such as `-4` for a bar counted in before the song's first beat, and keeps the clock playing or \
               paused; it passes no cue. A clock that plays runs its cues as its position \
               reaches them, each a `send` event `by` `clock` with its `clock` and its `beat`. A clock's position is \
               no revision, is kept on disk when it is paused or sought, and stands still after the canvas starts \
               again; `state get` shows every clock of the board. This changes no value and makes no event",
        example: "canvas clock song song seek 16",
        runs: Runs::Clock,
    },
    Command {
        takes: Takes {
            name: "content put",
            usage: "canvas content put --kind <kind> (--file <path> | --stdin)",
            arguments: &[],
            values: &["kind", "file"],
            flags: &["stdin"],
            repeats: &[],
        },
        does: "keep a content in the canvas's store, read from a file or stdin and checked as its kind, as `item \
               put` reads it, and print its hash and size; `item put --hash` then names it on any board without \
               sending it again. A content the store holds already is not written again. The store is the \
               canvas's, so it names no session. --kind model keeps a scene's model, a GLB or a glTF, checked as \
               the canvas checks one before it is sent, and a scene's node names it by the hash: {\"model\": \
               \"<hash>\"}. A glTF's buffers and images are inside it as `data:` URIs, or files beside it in its \
               folder or a subfolder, which are kept first, each by its hash, and named in the glTF by their store \
               names, `<hash>.bin`, `<hash>.png` or `<hash>.jpg`, in place of their paths; a URL, an absolute path \
               or a `..` is refused, as the command line follows paths in the glTF's folder alone. An image, a \
               sound, a model and a file beside a glTF hold up to 256 MiB, sent in parts of 16 MiB past 16 MiB; any \
               other kind at most 16 MiB",
        example: "canvas content put --kind image --file figure.png",
        runs: Runs::Content(OnContent::Put),
    },
    Command {
        takes: Takes {
            name: "content has",
            usage: "canvas content has <hash>...",
            arguments: &["<hash>..."],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "print which of these hashes the canvas's store lacks, each once, in the order given: the contents to \
               put before items name them",
        example: "canvas content has 4a7d1ed414474e40c3b2a19f0e5d6c7b",
        runs: Runs::Content(OnContent::Has),
    },
    Command {
        takes: Takes {
            name: "content get",
            usage: "canvas content get <hash> [--out <path>]",
            arguments: &["<hash>"],
            values: &["out"],
            flags: &[],
            repeats: &[],
        },
        does: "read a content of the canvas's store back by its hash: what the person handed over, which a \
               `handed` event names, or any other content of the store. With --out it is written to that file, \
               whole and checked against its hash, a file there already replaced, and the file's absolute path and \
               the content's size are printed: the bytes never pass through the agent's context. Without --out a \
               text of at most 65,536 bytes is printed as `text`; anything else asks for --out. A content of any \
               size is read, in parts of 16 MiB. The store keeps what the person handed over while the session's \
               log keeps the event, the newest 2 GiB of what only events name, and as long as a board names it",
        example: "canvas content get 4a7d1ed414474e40c3b2a19f0e5d6c7b --out handed/photo.png",
        runs: Runs::Content(OnContent::Get),
    },
    Command {
        takes: Takes {
            name: "snapshot",
            usage: "canvas snapshot <board> --out <path> [--item <item>] [--size <width>x<height>] \
                    [--at <clock>=<beats>]... [--state <name>=<value>]... [--full] [--look] \
                    [--session <session>]",
            arguments: &["<board>"],
            values: &["out", "item", "size", "at", "state", SESSION],
            flags: &["full", "look"],
            repeats: &["at", "state"],
        },
        does: "draw one of the session's boards, or with --item one item of it, off screen as the window draws the \
               board in front, write it as a PNG to the file --out names, and print the file's absolute path, its \
               size and the board's revision it shows. It is drawn at the window's scale and in its theme, from \
               the top, at the window's size or at --size, 16 to 4096 pixels a side, and works while the window is \
               covered or minimized. The file is the agent's: the canvas keeps no copy, and a file there already \
               is replaced. Since 0.1.0, it draws the board as it would stand at a moment, without moving the board \
               the person sees: each --at <clock>=<beats> is one moment, the clock at that position as a seek puts \
               it, a loop wrapping it and one below 0 a count-in, and a bare --at <beats> names the board's one \
               clock, `bad_arguments` on a board of none or several, which the command line asks the canvas for; \
               --state <name>=<value> puts a value of the board's state in place, read as its name's type as \
               `state set` reads it, in every moment, and in the one picture without --at. What a moment leaves out \
               stands as it stands now; no cue runs, no value or clock of the board changes, and no event is \
               recorded. One --at, or --state alone, gives one picture, and the answer adds `moments`, 1. Two to \
               16 --at give one picture of a frame for each, left to right in rows, each --size, under a band \
               that names its moment, such as `song 8, bar=2`, as many a row as fit in 4096 pixels: the answer \
               adds `moments`, their count, and `frames`, where each frame is in the picture, its band the `band` \
               pixels above its `y`, with the band's `words`. A strip past 4096 pixels a side is `too_large`. With \
               --full, a board whose layout has a `pages` node that gives the size of its page, as a deck of `canvas \
               slides`, is drawn as the full view draws it: that page alone, fitted to the picture, centred on the \
               full view's letterbox where the picture's shape is another, without the band that asks for sound; \
               any other board, and an item, as without it. `canvas export` takes each page of a deck so. With \
               --look, the answer adds `items`, what the picture shows of each item, as `canvas look` prints it; \
               not with two --at or more",
        example: "canvas snapshot plan --out plan.png --size 1280x800",
        runs: Runs::Snapshot,
    },
    Command {
        takes: Takes {
            name: "look",
            usage: "canvas look <board> [--item <item>] [--size <width>x<height>] [--at <clock>=<beats>] \
                    [--state <name>=<value>]... [--full] [--session <session>]",
            arguments: &["<board>"],
            values: &["item", "size", "at", "state", SESSION],
            flags: &["full"],
            repeats: &["state"],
        },
        does: "say in words what the person sees of one of the session's boards, where `board get` says what was \
               put: the canvas draws the board as `canvas snapshot` does, with the same options, and in place of a \
               picture the command prints the picture's `width` and `height`, the board's `revision`, and for \
               each item, in the board's order, or for the one of --item: `at`, where it is drawn, x and y of its \
               top left corner and its width and height in the picture's pixels, its title and caption with it; \
               `seen`, how much of that place is in the picture, `all`, `part` or `none`, so `none` for an item \
               further down than the first screen, and with no `at` for an item the board does not draw, as its \
               `shown` is false or its page of a `pages` node is not the one in front; `cut`, when the item leaves \
               out some of its content, as a long one is shown in part: `rows`, how many of a table's rows it \
               shows and how many the table has, `chars`, how many characters of a text, a Markdown document or a \
               styled text it shows, with `more_bytes`, how many bytes follow them, and `blocks`, how many of a \
               document's blocks it draws and how many there are; and for an image `drawn`, the width and height \
               its picture is drawn at, beside `pixels`, its file's, which say how far it is scaled. The store \
               keeps every content whole, and `canvas board get` reads it. The answer of `board apply`, `board \
               patch` and `item put` says the same `cut` of what it put, with each item's id as `item`, so a \
               look is not needed to learn that a table is cut. No file is written, and the look costs the \
               canvas a picture, so ask for it when the places matter",
        example: "canvas look plan --size 1280x800",
        runs: Runs::Look,
    },
    Command {
        takes: export::TAKES,
        does: export::DOES,
        example: export::EXAMPLE,
        runs: Runs::Export,
    },
    Command {
        takes: Takes {
            name: "events",
            usage: "canvas events [--since <n>] [--wait <seconds>] [--session <session>]",
            arguments: &[],
            values: &["since", "wait", SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "print one page of the session's events after --since, 0 when not given, oldest first, as the canvas \
               answers it: `events`, each with its `seq`, its `time` in seconds since the Unix epoch, its `board`, \
               `by`, what set it off, `person` for the person in the window, which `canvas kinds event` lists with \
               the rest, its `kind` and its `payload`, such as a `press` of a button with its `item` and `label`, or a \
               `send` an action of the board ran, with its `what` and `values`, and the pixel a click on an image \
               fell on as `point`; \
               `next`, what to pass as --since next time; and `dropped`, how many after --since the canvas no longer \
               keeps. With --wait, when there is no event yet, the command waits up to that many seconds, 110 at \
               most, and prints the first page that comes, or an empty page when none came: a watcher runs it again \
               and again from each `next`; `canvas wait` does that for it. `canvas kinds events` lists the kinds \
               of event the canvas sends",
        example: "canvas events --since 41 --wait 100",
        runs: Runs::Events,
    },
    Command {
        takes: Takes {
            name: "wait",
            usage: "canvas wait [--board <board>] [--by <who>] [--for <seconds>] [--since <n>] [--session <session>]",
            arguments: &[],
            values: &["board", "by", "for", "since", SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "wait for the session's next event, or the next of one board with --board, or the next set off by \
               --by: `person`, `stand_in`, `agent` or `clock`; and print it as `canvas events` prints a page, \
               {\"events\": [<event>], \"next\": <n>}, `next` what to pass as --since next time. It reads on \
               from --since, or else from the newest event the session's agent was given, so that an event that \
               came while the agent was busy is not missed. It waits as long as that takes, or --for that many \
               seconds at most, and then prints no event, with the `next` to read on from. Only the event it prints \
               is given to the agent: those it reads past stay unread on the person's board, for `canvas events`. It \
               runs `canvas events --wait` again and again, so it waits past the 110 seconds one call may wait: run \
               it in the background, and its end wakes the agent once the person acts",
        example: "canvas wait --by person --for 600",
        runs: Runs::Wait,
    },
    Command {
        takes: Takes {
            name: "watch",
            usage: "canvas watch [--since <n>] [--session <session>]",
            arguments: &[],
            values: &["since", SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "follow the session's events as they come, one JSON object a line, each printed as it comes: first \
               the canvas's answer, with `since`, where the watch starts, 0 when --since is past the newest \
               event, and `dropped`, how many after it the canvas no longer keeps; then each event after --since \
               that the canvas keeps, oldest first, as `canvas events` prints them, and from then on each new event \
               of the session, in the frame it happens. It runs until the watch ends, and then prints its last \
               line and exits with 1: `fell_behind` when the canvas held 1,000 events this command had not read, \
               after which a watch again from the last `seq` read misses none, and `not_running` when the canvas \
               ended. What an agent harness's monitor reads; a harness that can only run a command to its end runs \
               `canvas events --wait` instead",
        example: "canvas watch --since 41",
        runs: Runs::Watch,
    },
    Command {
        takes: Takes {
            name: "note add",
            usage: "canvas note add <board> [--item <item> [--point <x>,<y> | --at <x>,<y>,<z> [--node <id>]]] \
                    [--to <n>] (--file <path> | --stdin) [--session <session>]",
            arguments: &["<board>"],
            values: &["item", "point", "at", "node", "to", "file", SESSION],
            flags: &["stdin"],
            repeats: &[],
        },
        does: "write a note of the agent's on one of the session's boards, its text read from a file or stdin and \
               sent as written, 1 to 4,096 bytes of UTF-8 and not blank: on the board, on an item with --item, or \
               with --point at a pixel of an image item, x,y in the stored image's own pixels from its top left, as \
               an event's `point` gives one; with --at at a point of a scene item, x,y,z in the space of the node \
               --node names, as a `send` event's `at` gives one, or without --node in the scene's own metres, as its \
               `point` gives one, which shows as a pin over the view while nothing stands in front of it; or, with \
               --to and no place of its own, an answer to a note, by its number, which takes that note's place. It \
               prints the note's number: numbers start at 1 and are never given again while the board lasts. The \
               note is kept beside the board, in no revision, and a board holds at most 200 notes, the person's and \
               the agents' together. It marks the board's tab as `board show` does, without bringing it to the \
               front, and makes no event; the person's notes, written in the window, come as `note` events \
               (`canvas events`)",
        example: "canvas note add review --item after --point 240,160 --file note.txt",
        runs: Runs::Note(OnNote::Add),
    },
    Command {
        takes: Takes {
            name: "note list",
            usage: "canvas note list <board> [--session <session>]",
            arguments: &["<board>"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "print every note of one of the session's boards, oldest first, the person's and the agents': each \
               with its number `note`; `by`, who wrote it, `person` for the person in the window or `agent`, which \
               `canvas kinds event` lists with the rest; its `time`; its `item` and `point` when it has them; `to` for an \
               answer; and its `text`. Notes stay as documents change: `board apply` and `board patch` leave them, \
               those on an item the board no longer has among them, which show on an item of that id again when one \
               comes back, and `board remove` takes them along",
        example: "canvas note list review",
        runs: Runs::Note(OnNote::List),
    },
    Command {
        takes: Takes {
            name: "note remove",
            usage: "canvas note remove <board> <n> [--session <session>]",
            arguments: &["<board>", "<n>"],
            values: &[SESSION],
            flags: &[],
            repeats: &[],
        },
        does: "remove one of the agents' notes from one of the session's boards, by its number. A note of the \
               person's is refused, `bad_request`: the person's words are theirs, and only the person removes them, \
               in the window; answer one with `note add --to`. Removing a note that is not there is no failure, and \
               `removed` says whether one was; its number is not given again",
        example: "canvas note remove review 2",
        runs: Runs::Note(OnNote::Remove),
    },
    Command {
        takes: Takes {
            name: "say",
            usage: "canvas say <board> [--item <feed>] (--file <path> | --stdin) [--spans] [--wait <secs>] \
                    [--session <session>]",
            arguments: &["<board>"],
            values: &["item", "file", "wait", SESSION],
            flags: &["stdin", "spans"],
            repeats: &[],
        },
        does: "add a line of the agent's to a feed of one of the session's boards, such as the one `canvas chat` \
               makes: the board's only feed, or the one --item names; a board with no feed, or with several and no \
               --item, is `bad_arguments`, which names its feeds. The words are read from a file or stdin, never \
               from the command line: UTF-8 text, sent as one plain span without the one line end it may end with; \
               or, with --spans, a JSON array of spans as a styled text's, such as [{\"text\": \"Done\", \
               \"strong\": true}, {\"text\": \" - see the plot.\"}], each without `link`. A line holds 1 to 1,000 \
               spans and at most 16,384 bytes of words, not blank. It prints the canvas's answer: the `board`, the \
               `item`, the line's number `entry`, which starts at 1 and is never given again while the board lasts \
               (a board removed and made again numbers from 1), and `since`, the number of the session's newest \
               event as the line was made: read on from it with `canvas events --since` for what came after the \
               line. The feed keeps its newest 1,000 lines beside the board, in no revision, as notes are, and a \
               board its newest 2 MiB of lines over all its feeds; a line marks the board's tab as `board show` \
               does, without bringing it to the front, and makes no event. The person's lines come as `chat` events \
               (`canvas events`). With --wait <secs>, 1 to 110, the command then waits, up to that many seconds \
               from its start, for the person's next line in that feed, one sent after this one and not blank, read \
               from `since` on, and adds it as `reply`, the event as `canvas events` prints it, or `null` when none \
               came in time, and `next`, the number to read on from with --since: the reply's `seq`, or where the \
               reading stopped when none came; the events stay for `canvas events` as they were, and those it reads past stay unread \
               on the person's board, as it reads them as a peek, while the reply it prints is read once more on \
               its own, and so shows as read",
        example: "canvas say talk --file line.txt --wait 100",
        runs: Runs::Say,
    },
    Command {
        takes: Takes {
            name: "working",
            usage: "canvas working (<words>... [--secs <secs>] | --done) [--session <session>]",
            arguments: &["[<words>...]"],
            values: &["secs", SESSION],
            flags: &["done"],
            repeats: &[],
        },
        does: "say that the session's agent is at work, and on what, so that the person sees it between \"read\" and \
               the answer: the line under the title of each of the session's boards then ends with since when, for \
               about how long, and the words, such as \"at work since 14:05, about 5 min: running the tests\". The \
               words are the arguments, joined by a space: 1 to 160 bytes on one line, not blank; none begins with \
               `-`. --secs is how long the work is expected to take, 1 to 3,600, and 60 when not given. The line \
               goes with the session's next change, such as a `board apply`, a `state set` or a `say`, which the work \
               it named has become; with the next `canvas working`, which replaces it; with --done, which takes it \
               back and takes no words; and by itself once twice --secs have passed, so say it again when the work \
               takes longer or moves on. It prints the line as it stands, `working`, with its `words`, `since`, \
               `secs` and `until`, when it goes by itself, both in seconds since the Unix epoch, or `null` once it \
               is taken back. It is the agent's own line: no event, no revision, kept in memory only, and \
               `canvas status` reports it in the session's `listening`",
        example: "canvas working running the tests --secs 300",
        runs: Runs::Working,
    },
    Command {
        takes: Takes {
            name: "kinds",
            usage: "canvas kinds [<kind> | <part> | --all]",
            arguments: &["[<kind>|<part>]"],
            values: &[],
            flags: &["all"],
            repeats: &[],
        },
        does: "print what the running canvas knows, as it describes itself, or what the canvas that came with \
               this command line knows when none answers. Without a word: every kind an item can be, a line each \
               with what it shows, and the names of the other parts. With a kind, such as `canvas kinds image`: its \
               fields and their types, its limits, its live properties, the first build that has it, and what `item \
               put` reads it from with the options it takes. With a part: that part, such as `actions`, what a board \
               runs by itself, `triggers`, what runs them, `operators`, those of an expression, `events`, the kinds \
               of event, `targets`, what a track moves, `requests` or `limits`. With --all, everything at once, and \
               what only this command line knows",
        example: "canvas kinds image",
        runs: Runs::Kinds,
    },
    Command {
        takes: Takes {
            name: "mcp",
            usage: "canvas mcp",
            arguments: &[],
            values: &[],
            flags: &[],
            repeats: &[],
        },
        does: "serve these commands over MCP, the Model Context Protocol, on stdin and stdout, for a harness that \
               runs an agent's tools but gives it no shell; it prints no answer of its own, and ends as stdin does, \
               once the calls it took have answered. Its tools: `canvas`, one command line given as a list of \
               words, which answers the command's JSON object, with `stdin` for what --stdin reads and `picture` for \
               the PNG a snapshot wrote; `canvas_help`, the guide for agents, the protocol's sections, and what \
               `canvas help` and `canvas kinds` print; and `canvas_wait`, which waits for the person's next event \
               for up to 1,200 seconds. The session is CANVAS_SESSION's, as for the shell, and the commands read and \
               write the files the user may. A harness starts it with its own environment, such as Claude Code with \
               `claude mcp add --env CANVAS_SESSION=<desk> --transport stdio canvas -- <path to canvas> mcp`",
        example: "canvas mcp",
        runs: Runs::Mcp,
    },
];

/// Runs one command line as the system gives it, without the program's name, as [`run_os_to`] does with the
/// process's stdout.
pub fn run_os(args: impl IntoIterator<Item = OsString>, env: &Env) -> Output {
    run_os_to(args, env, &mut io::stdout())
}

/// Runs one command line as the system gives it, without the program's name. Every word a command takes is text,
/// so a word that is not UTF-8 is refused. A command that prints more than one line, `watch` or `guitar quiz`, writes
/// each but its last to `out` as it comes, flushed, and answers its last.
pub fn run_os_to(
    args: impl IntoIterator<Item = OsString>,
    env: &Env,
    out: &mut dyn Write,
) -> Output {
    let mut words = Vec::new();
    for (number, word) in (1..).zip(args) {
        match word.into_string() {
            Ok(word) => words.push(word),
            Err(word) => {
                return Output::Made(Answer::Failed(Failure::new(
                    Code::BadArguments,
                    format!(
                        "word {number} of the command line is not UTF-8: `{}`",
                        word.to_string_lossy()
                    ),
                    "give every word of the command line as UTF-8 text",
                )));
            }
        }
    }
    run_to(&words, env, out)
}

/// Runs one command line, given without the program's name, as [`run_to`] does with the process's stdout.
pub fn run(args: &[String], env: &Env) -> Output {
    run_to(args, env, &mut io::stdout())
}

/// Runs one command line, given without the program's name: what it prints last, one JSON object, which the exit code
/// follows. A command that prints more than one line, `watch` or `guitar quiz`, writes each but its last to `out` as
/// it comes, flushed; every other command writes nothing there.
pub fn run_to(args: &[String], env: &Env, out: &mut dyn Write) -> Output {
    if matches!(
        args.first().map(String::as_str),
        None | Some("help" | "--help" | "-h")
    ) {
        let named: Vec<&str> = args
            .iter()
            .skip(1)
            .map(String::as_str)
            .filter(|word| !matches!(*word, "-h" | "--help"))
            .collect();
        return Output::Made(help(&named, env));
    }
    // A name no command of this build has is a script of the kit's, when the kit holds one (canvas #80): the words
    // after it are the script's own, `--help` among them.
    if let Some(name) = args.first().filter(|name| !built_in(name)) {
        match scripts::find(name, env) {
            Ok(Some(script)) => return scripts::run(&script, &args[1..], env).into(),
            Ok(None) => {}
            Err(failure) => return Output::Made(Answer::Failed(failure)),
        }
    }
    let read =
        find(args).and_then(|(command, rest)| Ok((command, Words::read(&command.takes, rest)?)));
    let (command, words) = match read {
        Ok(read) => read,
        Err(failure) => return Output::Made(Answer::Failed(failure)),
    };
    if words.asks_help() {
        let named: Vec<&str> = command.takes.name.split(' ').collect();
        return Output::Made(help(&named, env));
    }
    match command.runs {
        Runs::Help => Output::Made(help(&[], env)),
        Runs::Start => launch::start(env).into(),
        Runs::Status => status(env).into(),
        Runs::Stop => launch::stop(env).into(),
        Runs::Restart => launch::restart(env).into(),
        Runs::Kit(kit) => from_kit(kit, &words, env).into(),
        Runs::Board(OnBoard::Get) if words.flag("document") => {
            board_document(&command.takes, &words, env).unwrap_or_else(Output::from)
        }
        Runs::Board(on) => board(on, &command.takes, &words, env).into(),
        Runs::Apply => looked(apply(&command.takes, &words, env)),
        Runs::Patch => looked(patch(&command.takes, &words, env)),
        Runs::Item(on) => item(on, &command.takes, &words, env).into(),
        Runs::Layout => layout(&command.takes, &words, env).into(),
        Runs::State(on) => state(on, &command.takes, &words, env).into(),
        Runs::Clock => clock(&command.takes, &words, env).into(),
        Runs::Content(on) => in_store(on, &command.takes, &words, env).into(),
        Runs::Snapshot => snapshot(&command.takes, &words, env).into(),
        Runs::Look => look(&command.takes, &words, env).into(),
        Runs::Export => export::run(&words, env).into(),
        Runs::Events => events(&command.takes, &words, env).into(),
        Runs::Wait => wait(&command.takes, &words, env).into(),
        Runs::Watch => watch(&command.takes, &words, env, out),
        Runs::Note(on) => note(on, &command.takes, &words, env).into(),
        Runs::Say => say(&command.takes, &words, env),
        Runs::Working => working(&command.takes, &words, env).into(),
        Runs::Quiz => guitar::quiz::run(&words, env, out),
        // The program runs `canvas mcp` itself, on its own stdin and stdout ([`crate::mcp::serve`]).
        Runs::Mcp => Output::Made(Answer::Failed(Failure::new(
            Code::BadArguments,
            "`canvas mcp` serves MCP on the program's own stdin and stdout, and runs as the program alone",
            "start it as its own process, `canvas mcp`, from the harness that runs the agent's tools",
        ))),
        Runs::Kinds => {
            let described = match socket_path(|name| env.var(name)) {
                Ok(socket) => known::describe(&socket),
                Err(failure) => Described::Failed(failure),
            };
            let asked = if words.flag("all") {
                content::Asked::All
            } else if words.arguments_from(0).is_empty() {
                content::Asked::Index
            } else {
                content::Asked::One(words.argument(0))
            };
            match content::kinds(&described, asked) {
                Ok(printed) => Output::Made(Answer::Done(printed)),
                Err(failure) => Output::Made(Answer::Failed(failure)),
            }
        }
    }
}

/// Whether a command of this build, or a group of them, has the name `word`, such as `status` or `board`: such a
/// name is never a script's (canvas #80).
fn built_in(word: &str) -> bool {
    word == "help"
        || COMMANDS
            .iter()
            .any(|command| command.takes.name.split(' ').next() == Some(word))
}

/// The command `args` begin with, and the words after its name.
fn find(args: &[String]) -> Result<(&'static Command, &[String]), Failure> {
    for command in &COMMANDS {
        let name: Vec<&str> = command.takes.name.split(' ').collect();
        if args.len() >= name.len() && args.iter().zip(&name).all(|(arg, word)| arg == word) {
            return Ok((command, &args[name.len()..]));
        }
    }
    let first = args.first().map_or("", String::as_str);
    // A group, such as `board`, names the commands it has.
    let group: Vec<&str> = COMMANDS
        .iter()
        .filter_map(|command| command.takes.name.strip_prefix(first)?.strip_prefix(' '))
        .collect();
    if group.is_empty() {
        return Err(Failure::new(
            Code::UnknownCommand,
            format!("this canvas has no command `{first}`"),
            "run `canvas help` for the commands it has",
        ));
    }
    let hint = format!(
        "`{first}` takes one of: {}; run `canvas help` for the commands it has",
        group.join(", ")
    );
    Err(match args.get(1) {
        Some(second) => Failure::new(
            Code::UnknownCommand,
            format!("this canvas has no command `{first} {second}`"),
            hint,
        ),
        None => Failure::new(
            Code::UnknownCommand,
            format!("`{first}` needs one of: {}", group.join(", ")),
            hint,
        ),
    })
}

/// Sends `call` to the canvas on `socket`, and gives its answer as it came; or, when the canvas refused the call for
/// something it lacks, the failure that says what, and how to get a canvas that has it ([`known::lacking`]). A call
/// that uses the full view is not sent to a canvas that lacks it, which says so ([`known::older_before`]).
pub(crate) fn ask(socket: &Path, call: &Call) -> Result<Reply, Failure> {
    if let Some(older) = known::older_before(socket, call) {
        return Err(older);
    }
    sent(socket, call)
}

/// [`ask()`], with no question asked of the canvas before the call goes.
pub(crate) fn sent(socket: &Path, call: &Call) -> Result<Reply, Failure> {
    let reply = client::call(socket, call)?;
    if let Answer::Failed(refusal) = &reply.answer
        && let Some(lacking) = known::lacking(socket, call, refusal)
    {
        return Err(lacking);
    }
    Ok(reply)
}

/// `canvas status`: the canvas's answer as it came, once its protocol is known to be this command line's.
fn status(env: &Env) -> Result<Reply, Failure> {
    let socket = socket_path(|name| env.var(name))?;
    let reply = client::call(&socket, &Call::new(None, Request::Status))?;
    if let Answer::Done(status) = &reply.answer {
        client::check_protocol(status)?;
    }
    Ok(reply)
}

/// A board command: its request, for the session that `--session` or `CANVAS_SESSION` names, and the canvas's
/// answer as it came. A command line the request cannot be made from is refused before any call.
fn board(on: OnBoard, takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = || id("board", words.argument(0));
    let request = match on {
        OnBoard::New => {
            let title = words.value("title").ok_or_else(|| {
                refused(
                    takes,
                    "`board new` needs --title, the title on the board's tab".to_owned(),
                )
            })?;
            check_label("title", title)?;
            Request::BoardNew {
                board: board()?,
                title: title.to_owned(),
            }
        }
        OnBoard::List => Request::BoardList {
            all: words.flag("all"),
            search: match words.value("search") {
                // Refused here as the canvas would refuse it (canvas #34).
                Some(search) => {
                    symbios_canvas_protocol::search_words(search)?;
                    Some(search.to_owned())
                }
                None => None,
            },
        },
        OnBoard::Get if words.value("out").is_some() && !words.flag("document") => {
            return Err(refused(
                takes,
                "`--out` writes the board's document to a file: give --document with it".to_owned(),
            ));
        }
        OnBoard::Get => Request::BoardGet {
            board: board()?,
            revision: words
                .value("revision")
                .map(|word| {
                    // Digits only: `parse` would take `+3` as well.
                    word.bytes()
                        .all(|byte| byte.is_ascii_digit())
                        .then(|| word.parse().ok())
                        .flatten()
                        .ok_or_else(|| {
                            refused(
                                takes,
                                format!(
                                    "`--revision` is a revision number such as 3, not `{word}`"
                                ),
                            )
                        })
                })
                .transpose()?,
        },
        OnBoard::Remove => Request::BoardRemove { board: board()? },
        OnBoard::Show => Request::BoardShow {
            board: board()?,
            full: match (words.flag("full"), words.flag("no-full")) {
                (true, true) => {
                    return Err(refused(
                        takes,
                        "`--full` shows the board in the full view and `--no-full` leaves it: give one of them"
                            .to_owned(),
                    ));
                }
                (true, false) => Some(true),
                (false, true) => Some(false),
                (false, false) => None,
            },
        },
    };
    let session = match on {
        // Every session's boards need no session: one the surroundings name is not read, so that a stale
        // `CANVAS_SESSION` cannot stand in the way. One given on the line is still checked.
        OnBoard::List if words.flag("all") => words
            .value(SESSION)
            .map(|name| id("session", name))
            .transpose()?,
        _ => session(words, env)?,
    };
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// `canvas board get --document` (canvas #93): the board as `board get` gives it ([`document::board_of`]), written as
/// the document `canvas board apply` takes ([`document::of_board`]), so that a later session edits it and applies it
/// again: the answer's result, in the order a document is written; or, with `--out`, a file, one key a line, written
/// whole ([`write_whole_as`]), so that an agent edits a part of it in place, and in the answer the file, the board and
/// the revision the file holds. An `--out` no file can be written to is refused before any call.
fn board_document(takes: &Takes, words: &Words, env: &Env) -> Result<Output, Refusal> {
    let out = words
        .value("out")
        .map(|out| writable(out, "the document"))
        .transpose()?;
    let result = board(OnBoard::Get, takes, words, env)?.into_result()?;
    let got = document::board_of(result)?;
    let (board, revision) = (got.board.clone(), got.revision);
    let document = document::of_board(got)?;
    let unwritten = |error: serde_json::Error| {
        Failure::new(
            Code::Internal,
            format!("the board's document does not write as JSON: {error}"),
            "this is a bug in the command line: report it with the command",
        )
    };
    let Some(out) = out else {
        // Printed as it is written, in its order, which a value read from it would not keep.
        let text = serde_json::to_string(&document).map_err(unwritten)?;
        let result = serde_json::from_str(&text).map_err(unwritten)?;
        return Ok(Output::Passed(Reply {
            line: format!(r#"{{"ok":true,"result":{text}}}"#),
            answer: Answer::Done(result),
        }));
    };
    let mut text = serde_json::to_string_pretty(&document).map_err(unwritten)?;
    text.push('\n');
    write_whole_as(
        &out,
        text.as_bytes(),
        "the document",
        "check that the directory can be written to, then ask again",
    )?;
    Ok(Output::Made(Answer::Done(
        json!({"path": out.to_string_lossy(), "board": board, "revision": revision}),
    )))
}

/// `canvas board apply`: the document read and checked, with the files its items name ([`document::read`]), and
/// applied ([`apply_read`]), for the session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as
/// it came, and the picture `--snapshot` asks for ([`Look`]).
fn apply(takes: &Takes, words: &Words, env: &Env) -> Result<(Reply, Option<Look>), Failure> {
    let board = id("board", words.argument(0))?;
    let path = document_path(takes, words)?;
    let session = apply_session(&board, words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    let look = Look::asked(words, &socket, &session, &board)?;
    let document = document::read(path, env)?;
    let asks = Asks {
        show: words.flag("show"),
        reset_state: words.flag("reset-state"),
        transient: words.flag("transient"),
    };
    let reply = apply_read(&socket, session, board, document, asks, env)?;
    Ok((reply, look))
}

/// What a `board_apply` asks of the canvas beside its document: the board's tab brought to the front, every value
/// of the board's state started again, and the revision a refresh rather than history (canvas #73).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Asks {
    pub(crate) show: bool,
    pub(crate) reset_state: bool,
    pub(crate) transient: bool,
}

/// The picture `--snapshot` asks for, of the board a command changed, once it is changed: drawn by the canvas on
/// `socket` for `session`, as `canvas snapshot` draws it, and written to `out`. It is a call of its own, after the
/// change: a session's boards are its own, so nothing comes between the two but the agent's own calls, and the
/// picture's `revision` says which revision it shows.
struct Look {
    socket: PathBuf,
    session: Id,
    board: Id,
    out: PathBuf,
}

impl Look {
    /// The picture `words` ask for with `--snapshot`, once a file can be written where it names ([`writable`]);
    /// `None` without it. It is checked before any call, so that a path no file can be written to changes nothing.
    fn asked(
        words: &Words,
        socket: &Path,
        session: &Id,
        board: &Id,
    ) -> Result<Option<Self>, Failure> {
        words
            .value(SNAPSHOT)
            .map(|out| {
                Ok(Self {
                    socket: socket.to_owned(),
                    session: session.clone(),
                    board: board.clone(),
                    out: writable(out, "the snapshot")?,
                })
            })
            .transpose()
    }

    /// Takes the picture, and gives what `canvas snapshot` prints for it, which says why when there is none: a
    /// canvas's refusal as it came, so that a code or a field this build does not know keeps its name.
    fn take(&self) -> Value {
        let request = Request::Snapshot {
            board: self.board.clone(),
            item: None,
            size: None,
            moments: None,
            full: false,
            look: false,
        };
        match picture(&self.socket, Some(self.session.clone()), request, &self.out) {
            Ok(saved) => json!(Answer::Done(saved)),
            Err(Refusal::Made(failure)) => json!(Answer::Failed(failure)),
            // INTENTIONAL: the line was read as an answer already, so it reads as JSON; should it not, the failure
            // read from it stands in.
            Err(Refusal::Passed { line, failure }) => {
                serde_json::from_str(&line).unwrap_or_else(|_| json!(Answer::Failed(failure)))
            }
        }
    }
}

/// What a command that changes a board prints: the canvas's answer as it came, or, with `--snapshot` and the change
/// done, its result with `snapshot` added: what `canvas snapshot` prints for the picture ([`Look::take`]), whether or
/// not there is one, for the change stands either way. A refused change takes no picture, and a result that is not an
/// object, which no canvas gives, is passed on as it came.
fn looked(made: Result<(Reply, Option<Look>), Failure>) -> Output {
    match made {
        Err(failure) => Output::Made(Answer::Failed(failure)),
        Ok((reply, None)) => Output::Passed(reply),
        Ok((Reply { line, answer }, Some(look))) => match answer {
            Answer::Done(Value::Object(mut fields)) => {
                fields.insert(SNAPSHOT.to_owned(), look.take());
                Output::Made(Answer::Done(Value::Object(fields)))
            }
            answer => Output::Passed(Reply { line, answer }),
        },
    }
}

/// A kit command ([`crate::kit`]): the document it writes from its words, read and checked as `board apply` reads a
/// file's ([`document::read_text`]), its styled texts and code views named by their hashes, so that each is sent only
/// when the store lacks it ([`document::by_hash`]), and applied as `board apply` applies it ([`apply_read`]), for the
/// session that `--session` or `CANVAS_SESSION` names, which is checked before the kit command opens any file, as is
/// the file `--snapshot` names. Once the board is applied, the answer is the canvas's with the fields the kit command
/// adds, `snapshot` for the picture `--snapshot` asks for ([`Look`]), and, for a kit command that waits ([`Wait`]),
/// `answer`: the event it waited for, or `null` ([`waited`]), read once the board is applied, for the wait's seconds
/// from the command's start. A failure while waiting fails the command, which says that the board is applied. Any other
/// answer of the canvas's, and a result that is not an object, which no canvas gives, is the canvas's as it came. A
/// kit command that writes a file in place of a board ([`Kit::write_file`]) writes it, and answers, without a session
/// or a canvas.
fn from_kit(kit: Kit, words: &Words, env: &Env) -> Result<Value, Refusal> {
    let started = Instant::now();
    // A command that writes a file in place of a board, as `chart --write` does, needs no board, no session and no
    // canvas.
    if let Some(written) = kit.write_file(words, env) {
        return Ok(written?);
    }
    let board = kit.board(words)?;
    let session = apply_session(&board, words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    let look = Look::asked(words, &socket, &session, &board)?;
    let Written {
        document,
        show,
        reset_state,
        wait,
        adds,
    } = kit.write(words, env)?;
    let mut document = document::read_text(&document.to_string(), env)?;
    document::by_hash(&mut document)?;
    // The kit commands that refresh a board take --transient (canvas #73); the others never give it.
    let asks = Asks {
        show,
        reset_state,
        transient: words.flag("transient"),
    };
    let mut result =
        apply_read(&socket, session.clone(), board.clone(), document, asks, env)?.into_result()?;
    if let Value::Object(fields) = &mut result {
        fields.extend(adds);
        if let Some(look) = look {
            fields.insert(SNAPSHOT.to_owned(), look.take());
        }
        if let Some(wait) = wait {
            let until = started + Duration::from_secs(wait.secs.into());
            let answer = waited(&socket, &session, &board, &wait, until).map_err(|refusal| {
                let (Refusal::Made(failure) | Refusal::Passed { failure, .. }) = refusal;
                Refusal::Made(Failure {
                    message: format!(
                        "board `{board}` is applied, and waiting for its `{}` failed: {}",
                        wait.what, failure.message
                    ),
                    ..failure
                })
            })?;
            let (answer, next) = answer;
            fields.insert("answer".to_owned(), answer);
            fields.insert("next".to_owned(), next.into());
        }
    }
    Ok(result)
}

/// How a page of events is read beyond its `since` and its wait (canvas #46): as a peek, which gives the agent none of
/// its events, so that they stay unread on the person's board; and up to which event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Reading {
    peek: bool,
    until: Option<u64>,
}

/// One page of the session's events after `since`, waiting up to `wait_secs` for one, read as `reading` says: its
/// events as they came, and its `next`. A page that does not read as one fails.
fn events_page(
    socket: &Path,
    session: &Id,
    since: u64,
    wait_secs: u32,
    Reading { peek, until }: Reading,
) -> Result<(Vec<Value>, u64), Refusal> {
    let call = Call::new(
        Some(session.clone()),
        Request::Events {
            since,
            wait_secs,
            peek,
            until,
        },
    );
    let page = ask(socket, &call)?.into_result()?;
    let next = page["next"].as_u64();
    if let (Value::Object(mut fields), Some(next)) = (page, next)
        && let Some(Value::Array(events)) = fields.remove("events")
    {
        return Ok((events, next));
    }
    Err(Refusal::Made(Failure::new(
        Code::Internal,
        "the canvas's page of events does not read: it lacks its list of `events` or its `next`",
        "this is a bug in the canvas or in this command line: report it with the command",
    )))
}

/// The first event of the session's log that answers the ask on `board` that `wait` is for ([`Wait::is_answer`]), as
/// `canvas events` prints it, read from the wait's `since` on until `until`, and then what the log holds by then
/// ([`answer_read`]); `null` when none was among them; with the number to read on from. The events read stay in the
/// log, for `canvas events`, and unread on the person's board, but for the answer, which is given to the agent.
fn waited(
    socket: &Path,
    session: &Id,
    board: &Id,
    wait: &Wait,
    until: Instant,
) -> Result<(Value, u64), Refusal> {
    answer_read(
        socket,
        session,
        || until.saturating_duration_since(Instant::now()),
        wait.since,
        |event| wait.is_answer(board, event),
    )
}

/// The first event of the session's log that `is_answer` takes, read from `since` on as [`first_answer`] reads, with
/// `left` giving the time left; `null` when none was among them; with the number to read on from, as
/// [`first_answer`] gives it. Each page is read as a peek, which gives the agent
/// none of its events (canvas #46): the command prints only the answer, so the events it reads past stay unread on
/// the person's board. The answer found is then read once more, alone, from the event before it up to it and not as
/// a peek, so that it is given to the agent as the command prints it. When that read fails, or comes back without it,
/// as the log let it go meanwhile, the answer is printed all the same, and stays unread.
///
/// A canvas from before `peek` cannot read it, and is read as before, without one: it shows the person no receipts.
fn answer_read(
    socket: &Path,
    session: &Id,
    left: impl FnMut() -> Duration,
    since: u64,
    is_answer: impl Fn(&Value) -> bool,
) -> Result<(Value, u64), Refusal> {
    let peeks = std::cell::Cell::new(true);
    let (found, next) = first_answer(
        |since, wait_secs| {
            if peeks.get() {
                let peek = Reading {
                    peek: true,
                    until: None,
                };
                match events_page(socket, session, since, wait_secs, peek) {
                    Err(refusal) if cannot_peek(refusal.failure()) => peeks.set(false),
                    read => return read,
                }
            }
            events_page(socket, session, since, wait_secs, Reading::default())
        },
        left,
        since,
        is_answer,
    )?;
    if peeks.get()
        && let Some(seq) = found["seq"].as_u64().filter(|seq| *seq > 0)
    {
        let alone = Reading {
            peek: false,
            until: Some(seq),
        };
        // INTENTIONAL: the answer is printed as it was found whatever this read says; it only gives it to the agent.
        let _ = events_page(socket, session, seq - 1, 0, alone);
    }
    Ok((found, next))
}

/// Whether `failure` is a canvas's refusal of an `events` call's `peek`, which a canvas from before it cannot read:
/// as the call it could not read, or as the older canvas the command line took it for ([`known::lacking`]).
fn cannot_peek(failure: &Failure) -> bool {
    matches!(failure.code, Code::BadRequest | Code::OlderCanvas)
        && failure.message.contains("unknown field `peek`")
}

/// The first event that `is_answer` takes, read from `since` on in the pages `page` gives, each the events after a
/// number, and the number to read on from, as [`events_page`] gives them; `null` when none was among them. With it,
/// the number to read on from: the answer's `seq`, so that what came after it in its page is read again, or the last
/// page's `next` when there is none. While
/// `left` gives time left, each page waits for it, in whole seconds rounded up so that the wait's last part is waited
/// for too, and at most [`MAX_WAIT_SECS`]. Once the time is up, what the log holds by then is still read, without
/// waiting, up to the first page that is not full, of fewer than [`MAX_EVENTS_PAGE`] events, or that does not move
/// on, as from a canvas that misreads: so events that keep coming, such as from a slider that sends, keep the reading
/// no longer than the time and a page.
fn first_answer(
    mut page: impl FnMut(u64, u32) -> Result<(Vec<Value>, u64), Refusal>,
    mut left: impl FnMut() -> Duration,
    since: u64,
    is_answer: impl Fn(&Value) -> bool,
) -> Result<(Value, u64), Refusal> {
    let mut since = since;
    loop {
        let left = left();
        let wait_secs = u32::try_from(left.as_millis().div_ceil(1000))
            .unwrap_or(MAX_WAIT_SECS)
            .min(MAX_WAIT_SECS);
        let (events, next) = page(since, wait_secs)?;
        let full = events.len() >= MAX_EVENTS_PAGE;
        if let Some(answer) = events.into_iter().find(|event| is_answer(event)) {
            let seq = answer["seq"].as_u64().unwrap_or(next);
            return Ok((answer, seq));
        }
        if left.is_zero() && (!full || next == since) {
            return Ok((Value::Null, next));
        }
        // A `since` past the newest event reads as 0, as the canvas reads it, so `next` may be less than `since`.
        since = next;
    }
}

/// The session a board is applied for: the one `--session` or `CANVAS_SESSION` names. Without one, nothing is read or
/// sent, as the board would be refused after every file went: the refusal is the canvas's own.
fn apply_session(board: &Id, words: &Words, env: &Env) -> Result<Id, Failure> {
    let request = Request::BoardApply {
        keys: Default::default(),
        when: Vec::new(),
        board: board.clone(),
        title: None,
        items: Vec::new(),
        layout: None,
        state: State::new(),
        clocks: Default::default(),
        tracks: Vec::new(),
        transitions: Vec::new(),
        show: false,
        reset_state: false,
        transient: false,
    };
    Call::new(session(words, env)?, request)
        .require_session()
        .cloned()
}

/// `board` made what `document` says, for `session`, as `board apply` makes it: the contents the canvas's store lacks
/// put there, each once, and no other, and the board applied in one call, with what `asks` says, with the canvas's
/// answer as it came. A refusal on the way, such as a store that is full, is the answer, and the board is left as it
/// was. A board that uses the full view, which a canvas that lacks it would refuse, sends nothing to one
/// ([`known::older_before`]).
pub(crate) fn apply_read(
    socket: &Path,
    session: Id,
    board: Id,
    document: Document,
    asks: Asks,
    env: &Env,
) -> Result<Reply, Failure> {
    let files = document.files;
    let request = Request::BoardApply {
        board,
        title: document.title,
        items: document.items,
        layout: document.layout,
        state: document.state,
        keys: document.keys,
        when: document.when,
        clocks: document.clocks,
        tracks: document.tracks,
        transitions: document.transitions,
        show: asks.show,
        reset_state: asks.reset_state,
        transient: asks.transient,
    };
    let call = Call::new(Some(session), request);
    if let Some(older) = known::older_before(socket, &call) {
        return Err(older);
    }
    if let Some(refusal) = put_lacking(socket, &files, env, Failure::document)? {
        return Ok(refusal);
    }
    sent(socket, &call)
}

/// `canvas board patch`: the patch read and checked as far as that can be told without the board, with the files its
/// puts name ([`document::read_patch`]); the contents the canvas's store lacks put there, as for `board apply`; and
/// the patch in one call, for the session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as
/// it came, and the picture `--snapshot` asks for ([`Look`]).
fn patch(takes: &Takes, words: &Words, env: &Env) -> Result<(Reply, Option<Look>), Failure> {
    let board = id("board", words.argument(0))?;
    let path = document_path(takes, words)?;
    let session = Call::new(
        session(words, env)?,
        Request::BoardPatch {
            board: board.clone(),
            changes: Vec::new(),
            show: false,
            transient: false,
        },
    )
    .require_session()?
    .clone();
    let socket = socket_path(|name| env.var(name))?;
    let look = Look::asked(words, &socket, &session, &board)?;
    let patch = document::read_patch(path, env)?;
    if let Some(refusal) = put_lacking(&socket, &patch.files, env, Failure::patch)? {
        return Ok((refusal, look));
    }
    let request = Request::BoardPatch {
        board,
        changes: patch.changes,
        show: words.flag("show"),
        transient: words.flag("transient"),
    };
    let reply = ask(&socket, &Call::new(Some(session), request))?;
    Ok((reply, look))
}

/// Where `board apply`, `board patch` and `ask` read their document: the file `--file` names, or stdin for `--stdin`.
pub(crate) fn document_path<'a>(
    takes: &Takes,
    words: &'a Words,
) -> Result<Option<&'a str>, Failure> {
    match source(takes, words)? {
        Source::File(path) => Ok(Some(path)),
        Source::Stdin => Ok(None),
        Source::Hash(_) => Err(refused(
            takes,
            format!(
                "`{}` reads a document, and names none by its hash",
                takes.name
            ),
        )),
    }
}

/// Puts in the canvas's store, each once, the contents of `files` that it lacks, as `content_has` says, and no
/// other: `None` once they are there, or the canvas's answer that refused one on the way, such as a store that is
/// full, which is then the command's answer. A file that changed since it was read is a problem at its place,
/// which `problems` says as the document's or the patch's.
fn put_lacking(
    socket: &Path,
    files: &[document::Named],
    env: &Env,
    problems: fn(Vec<Problem>) -> Failure,
) -> Result<Option<Reply>, Failure> {
    if files.is_empty() {
        return Ok(None);
    }
    let hashes = files.iter().map(|file| file.hash.clone()).collect();
    let reply = ask(socket, &Call::new(None, Request::ContentHas { hashes }))?;
    let Answer::Done(result) = &reply.answer else {
        return Ok(Some(reply));
    };
    let lacking: ContentLacking = serde_json::from_value(result.clone()).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the canvas's answer to `content_has` does not read: {error}"),
            "this is a bug in the canvas or in this command line: report it with the command",
        )
    })?;
    for hash in &lacking.lacking {
        // A hash the canvas names that was not asked about is passed over: nothing here holds it.
        let Some(file) = files.iter().find(|file| file.hash == *hash) else {
            continue;
        };
        let bytes = file
            .stored(env)
            .map_err(|problem| problems(vec![problem]))?;
        let reply = put_content(socket, bytes)?;
        if !reply.answer.is_ok() {
            return Ok(Some(reply));
        }
    }
    Ok(None)
}

/// Keeps `bytes` in the canvas's store on `socket`, the one way the command line puts a content: in one `content_put`
/// up to [`MAX_CONTENT_BYTES`], the most a call carries, and past it in parts of that size with `content_part` (canvas
/// #60), each at the `received` the answer before gave, so that a second client putting the same content, or a put
/// the canvas dropped and starts again, is followed. Answers the canvas's answer: for a put in parts, once the whole is
/// in the store, a `content_put`'s answer of the whole ([`ContentKept`]), so that every put prints alike; or the
/// answer that refused a part, as it came. A canvas whose `received` does not move forward twice in a row is a
/// failure of its own, [`Code::Internal`], rather than a loop: each part goes at the `received` the canvas gave, which
/// it takes, and a put the canvas dropped answers 0, where the next part is taken, so a canvas that takes neither is
/// a bug in it, not a disk that failed. One from before `content_part` is told as older ([`ask()`]). A content of up to
/// [`MAX_CONTENT_BYTES`] goes in one call, so a canvas from before parts takes it as it did.
fn put_content(socket: &Path, bytes: Vec<u8>) -> Result<Reply, Failure> {
    if bytes.len() <= MAX_CONTENT_BYTES {
        let put = Request::ContentPut {
            bytes: Bytes(bytes),
        };
        return ask(socket, &Call::new(None, put));
    }
    let hash = ContentHash::of(&bytes);
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let mut received = 0_u64;
    let mut stalled = 0;
    loop {
        let from = usize::try_from(received).unwrap_or(usize::MAX);
        let to = from.saturating_add(MAX_CONTENT_BYTES).min(bytes.len());
        let part = Request::ContentPart {
            hash: hash.clone(),
            size,
            offset: received,
            bytes: Bytes(bytes[from..to].to_vec()),
        };
        let reply = ask(socket, &Call::new(None, part))?;
        let Answer::Done(result) = &reply.answer else {
            return Ok(reply);
        };
        let kept = serde_json::from_value::<ContentPartKept>(result.clone())
            .ok()
            .filter(|kept| kept.hash == hash && kept.size == size && kept.received <= size)
            .ok_or_else(|| {
                Failure::new(
                    Code::Internal,
                    format!(
                        "the canvas's answer to a part of `{hash}` is not where a put of {size} bytes stands: {result}"
                    ),
                    "this is a bug in the canvas or in this command line: report it with the command",
                )
            })?;
        if kept.received == size {
            let whole = Answer::done(ContentKept { hash, size });
            let line = serde_json::to_string(&whole).map_err(|error| {
                Failure::new(
                    Code::Internal,
                    format!("the answer of a put in parts could not be written: {error}"),
                    "this is a bug in the command line: report it with the command",
                )
            })?;
            return Ok(Reply {
                line,
                answer: whole,
            });
        }
        // A part not taken, or a put the canvas dropped and starts again, leaves `received` where it was or behind.
        stalled = if kept.received > received {
            0
        } else {
            stalled + 1
        };
        if stalled == 2 {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "the canvas took no part of `{hash}` twice in a row, each sent where it said, and holds {} of \
                     its {size} bytes",
                    kept.received
                ),
                "this is a bug in the canvas: report it with the command",
            ));
        }
        received = kept.received;
    }
}

/// An item command: its request, for the session that `--session` or `CANVAS_SESSION` names, and the canvas's
/// answer as it came. A put's content is read and checked here, and a command line the request cannot be made from
/// is refused before any call.
fn item(on: OnItem, takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = id("board", words.argument(0))?;
    let item = id("item", words.argument(1))?;
    let request = match on {
        OnItem::Put => {
            let kind = words.value("kind").ok_or_else(|| {
                refused(
                    takes,
                    format!(
                        "`item put` needs --kind, one of {}",
                        Content::KINDS.join(", ")
                    ),
                )
            })?;
            let from = source(takes, words)?;
            // The words first, which cost nothing to check, then the content, which is read.
            for what in ["title", "caption", "alt"] {
                if let Some(label) = words.value(what) {
                    check_label(what, label)?;
                }
            }
            let alt = words.value("alt");
            let content = match from {
                // A sound's file goes to the canvas's store first, and the item names it by its hash (canvas #30):
                // the store keeps it once, however many items play it.
                Source::File(_) | Source::Stdin if kind == "sound" => {
                    let path = match from {
                        Source::File(path) => Some(path),
                        _ => None,
                    };
                    let bytes = content::load_stored(kind, path, alt, env)?;
                    let hash = ContentHash::of(&bytes);
                    let socket = socket_path(|name| env.var(name))?;
                    let reply = put_content(&socket, bytes)?;
                    if !reply.answer.is_ok() {
                        return Ok(reply);
                    }
                    content::stored_sound(hash)
                }
                // An image past what its `item_put` carries goes to the canvas's store first, in parts, and the item
                // names it by its hash, as a sound does (canvas #60); a smaller one rides in its item, as before.
                Source::File(_) | Source::Stdin if kind == "image" => {
                    let path = match from {
                        Source::File(path) => Some(path),
                        _ => None,
                    };
                    let bytes = content::load_stored(kind, path, alt, env)?;
                    if bytes.len() <= MAX_CONTENT_BYTES {
                        Content::Image {
                            image: Bytes(bytes),
                            alt: alt.map(str::to_owned),
                        }
                    } else {
                        let hash = ContentHash::of(&bytes);
                        let socket = socket_path(|name| env.var(name))?;
                        let reply = put_content(&socket, bytes)?;
                        if !reply.answer.is_ok() {
                            return Ok(reply);
                        }
                        Content::Stored {
                            kind: Kind::Image,
                            hash,
                            alt: alt.map(str::to_owned),
                        }
                    }
                }
                // A scene's models go to the canvas's store first, those it lacks, each named by its hash in its node
                // (canvas #22): the scene is held as it is put.
                Source::File(_) | Source::Stdin if kind == "scene" => {
                    if alt.is_some() {
                        return Err(refused(
                            takes,
                            "`--alt` is for an image, and this item is a scene".to_owned(),
                        ));
                    }
                    let path = match from {
                        Source::File(path) => Some(path),
                        _ => None,
                    };
                    let (content, files) = content::load_scene(path, env)?;
                    // Each model, and the files beside a glTF that it names, each content once.
                    let mut named = std::collections::HashSet::new();
                    let mut puts: Vec<document::Named> = Vec::new();
                    for file in files {
                        let beside = file
                            .beside
                            .into_iter()
                            .map(|beside| (beside.hash, content::BESIDE, beside.path));
                        let model = (file.hash, content::MODEL, file.path);
                        for (hash, kind, path) in std::iter::once(model).chain(beside) {
                            if named.insert(hash.clone()) {
                                puts.push(document::Named {
                                    hash,
                                    kind: kind.to_owned(),
                                    path,
                                    at: file.at.clone(),
                                    item: item.clone(),
                                    held: None,
                                });
                            }
                        }
                    }
                    let files = puts;
                    let socket = socket_path(|name| env.var(name))?;
                    if let Some(refusal) = put_lacking(&socket, &files, env, first_problem)? {
                        return Ok(refusal);
                    }
                    content
                }
                Source::File(path) => content::load(kind, Some(path), alt, env)?,
                Source::Stdin => content::load(kind, None, alt, env)?,
                Source::Hash(hash) => content::named(kind, hash, alt)?,
            };
            Request::ItemPut {
                board,
                item: Item {
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    links: Default::default(),
                    live: Default::default(),
                    id: item,
                    title: words.value("title").map(str::to_owned),
                    caption: words.value("caption").map(str::to_owned),
                    content,
                },
                transient: words.flag("transient"),
            }
        }
        OnItem::Remove => Request::ItemRemove { board, item },
    };
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// The failure of the first of `problems`, of which there is at least one, as a command that reads no document says
/// it: a model file of a scene `item put` reads that changed before it was sent.
fn first_problem(problems: Vec<Problem>) -> Failure {
    match problems.into_iter().next() {
        Some(problem) => Failure::new(problem.code, problem.message, problem.hint),
        None => Failure::new(
            Code::Internal,
            "a put was refused with no problem",
            "this is a bug in the command line: report it with the command",
        ),
    }
}

/// Where a command reads a content from: `--file`, `--stdin`, or, for a command that takes it, `--hash`, which names
/// one the canvas's store holds.
enum Source<'a> {
    File(&'a str),
    Stdin,
    Hash(&'a str),
}

/// The one source of a content that `words` give, of those the command takes.
fn source<'a>(takes: &Takes, words: &'a Words) -> Result<Source<'a>, Failure> {
    let given: Vec<Source<'a>> = [
        words.value("file").map(Source::File),
        words.flag("stdin").then_some(Source::Stdin),
        words.value("hash").map(Source::Hash),
    ]
    .into_iter()
    .flatten()
    .collect();
    let takes_hash = takes.values.contains(&"hash");
    let options = if takes_hash {
        "--file, --stdin and --hash"
    } else {
        "--file and --stdin"
    };
    let mut given = given.into_iter();
    match (given.next(), given.next()) {
        (Some(source), None) => Ok(source),
        (Some(_), Some(_)) => Err(refused(
            takes,
            format!(
                "`{}` takes one of {options}, and was given more",
                takes.name
            ),
        )),
        (None, _) => Err(refused(
            takes,
            format!(
                "`{}` needs its content: {}",
                takes.name,
                if takes_hash {
                    "--file <path>, --stdin, or --hash <hash>"
                } else {
                    "--file <path>, or --stdin"
                }
            ),
        )),
    }
}

/// A content command, for the canvas's store, which is no session's: `content put` keeps a content read and checked
/// as its kind, as `item put` reads it, a glTF's files beside it first, those the store lacks (canvas #22), in parts
/// past what one call carries ([`put_content`], canvas #60), `content has` asks which hashes the store lacks, and
/// `content get` reads a content back ([`get_content`], canvas #81).
fn in_store(on: OnContent, takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let request = match on {
        OnContent::Get => return get_content(takes, words, env),
        OnContent::Put => {
            let kind = words.value("kind").ok_or_else(|| {
                refused(
                    takes,
                    format!(
                        "`content put` needs --kind, one of {}, or `{}` for a scene's model: the content is checked \
                         as its kind, and kept as an item of the kind keeps it",
                        Content::KINDS.join(", "),
                        content::MODEL
                    ),
                )
            })?;
            let bytes = match source(takes, words)? {
                Source::File(path) if kind == content::MODEL => {
                    let model = content::load_model(Some(path), env)?;
                    // The files beside a glTF go first: no item names them, so a problem with one is said of the
                    // model's file.
                    let item = Id::new(content::MODEL)?;
                    let files: Vec<document::Named> = model
                        .beside
                        .into_iter()
                        .map(|beside| document::Named {
                            hash: beside.hash,
                            kind: content::BESIDE.to_owned(),
                            path: beside.path,
                            at: path.to_owned(),
                            item: item.clone(),
                            held: None,
                        })
                        .collect();
                    let socket = socket_path(|name| env.var(name))?;
                    if let Some(refusal) = put_lacking(&socket, &files, env, first_problem)? {
                        return Ok(refusal);
                    }
                    model.bytes
                }
                Source::File(path) => content::load_stored(kind, Some(path), None, env)?,
                Source::Stdin => content::load_stored(kind, None, None, env)?,
                Source::Hash(_) => {
                    return Err(refused(
                        takes,
                        "`content put` reads a content, and names none by its hash".to_owned(),
                    ));
                }
            };
            let socket = socket_path(|name| env.var(name))?;
            return put_content(&socket, bytes);
        }
        OnContent::Has => Request::ContentHas {
            hashes: words
                .arguments_from(0)
                .iter()
                .map(|word| {
                    word.parse::<ContentHash>().map_err(|error| {
                        let mut failure = Failure::from(error);
                        failure.message = format!("`{word}` is not a hash: {}", failure.message);
                        failure
                    })
                })
                .collect::<Result<_, _>>()?,
        },
    };
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(None, request))
}

/// `canvas content get` (canvas #81): the content of the canvas's store that the hash names, read back part by part
/// (`content_get`), each part asked for where the last ended, and checked whole against the hash, as the canvas reads
/// a part without the rest. With `--out` it goes to that file, checked before any call ([`writable`]): written beside
/// it as the parts come, and moved into its place once it is whole and matches, so that the file is never seen half
/// written or spoiled. Without `--out` a text of at most [`MAX_STATE_TEXT_BYTES`] bytes is printed in the answer;
/// a longer content, and one that is no UTF-8, are refused with a hint at `--out`. Prints a [`ContentGot`]; an answer
/// of the canvas that refuses a part is printed as it came. A canvas from before `content_get` is told as older
/// ([`ask()`]).
fn get_content(takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let word = words.argument(0);
    let hash = word.parse::<ContentHash>().map_err(|error| {
        let mut failure = Failure::from(error);
        failure.message = format!("`{word}` is not a hash: {}", failure.message);
        failure
    })?;
    let out = words
        .value("out")
        .map(|out| writable(out, "the content"))
        .transpose()?;
    let socket = socket_path(|name| env.var(name))?;
    let beside = out.as_ref().map(|path| {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        path.with_file_name(format!(".{name}.{}.part", std::process::id()))
    });
    let read = read_content(takes, &socket, &hash, beside.as_deref());
    let got = match (read, &out, &beside) {
        (Ok(Ok((size, _))), Some(out), Some(beside)) => fs::rename(beside, out)
            .map(|()| ContentGot {
                hash,
                size,
                path: Some(out.to_string_lossy().into_owned()),
                text: None,
            })
            .map_err(|error| {
                Failure::new(
                    Code::Io,
                    format!("could not write the content to {}: {error}", out.display()),
                    "check that the directory can be written to, then ask again",
                )
            }),
        (Ok(Ok((size, text))), ..) => String::from_utf8(text)
            .map(|text| ContentGot {
                hash,
                size,
                path: None,
                text: Some(text),
            })
            .map_err(|_| {
                refused(
                    takes,
                    "the content is no text in UTF-8, which alone is printed: name a file to write it to with \
                     --out <path>"
                        .to_owned(),
                )
            }),
        // The canvas's own refusal of a part, as it came.
        (Ok(Err(reply)), ..) => {
            clear_away(beside.as_deref());
            return Ok(reply);
        }
        (Err(failure), ..) => Err(failure),
    };
    let got = got.inspect_err(|_| clear_away(beside.as_deref()))?;
    let whole = Answer::done(got);
    let line = serde_json::to_string(&whole).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the answer of a content read back could not be written: {error}"),
            "this is a bug in the command line: report it with the command",
        )
    })?;
    Ok(Reply {
        line,
        answer: whole,
    })
}

/// Removes the file a content was being written to beside its place, when there is one.
fn clear_away(beside: Option<&Path>) {
    if let Some(beside) = beside {
        // INTENTIONAL: the file beside may never have been made; then there is nothing to clear away.
        let _ = fs::remove_file(beside);
    }
}

/// Reads the content `hash` from the canvas on `socket`, part by part: into the file `beside`, or without one into
/// memory, for a text of at most [`MAX_STATE_TEXT_BYTES`] bytes. Answers the content's size, and the bytes read into
/// memory; or the canvas's answer that refused a part. The whole is checked against `hash`: a content that does not
/// match its name is [`Code::BadContent`], and an answer that does not go on where the last ended is
/// [`Code::Internal`].
fn read_content(
    takes: &Takes,
    socket: &Path,
    hash: &ContentHash,
    beside: Option<&Path>,
) -> Result<Result<(u64, Vec<u8>), Reply>, Failure> {
    let unwritten = |error: io::Error| {
        Failure::new(
            Code::Io,
            format!("could not write the content beside the file --out names: {error}"),
            "check that the directory can be written to and that the disk has room, then ask again",
        )
    };
    let mut file = beside.map(File::create).transpose().map_err(unwritten)?;
    let mut hasher = ContentHasher::new();
    let mut text = Vec::new();
    let mut at = 0_u64;
    loop {
        let part = Request::ContentGet {
            hash: hash.clone(),
            offset: (at > 0).then_some(at),
        };
        let reply = ask(socket, &Call::new(None, part))?;
        let Answer::Done(result) = &reply.answer else {
            return Ok(Err(reply));
        };
        let read = serde_json::from_value::<ContentRead>(result.clone())
            .ok()
            .filter(|read| {
                let ends = at.checked_add(u64::try_from(read.bytes.len()).unwrap_or(u64::MAX));
                read.hash == *hash
                    && read.offset == at
                    && ends.is_some_and(|ends| ends <= read.size)
                    && (!read.bytes.is_empty() || at == read.size)
            })
            .ok_or_else(|| {
                Failure::new(
                    Code::Internal,
                    format!("the canvas's answer to a read of `{hash}` from {at} is not the content's next part"),
                    "this is a bug in the canvas or in this command line: report it with the command",
                )
            })?;
        hasher.update(read.bytes.as_slice());
        match &mut file {
            Some(file) => file.write_all(read.bytes.as_slice()).map_err(unwritten)?,
            None if read.size > MAX_STATE_TEXT_BYTES as u64 => {
                return Err(refused(
                    takes,
                    format!(
                        "the content holds {} bytes, and a text of at most {MAX_STATE_TEXT_BYTES} is printed: name \
                         a file to write it to with --out <path>",
                        read.size
                    ),
                ));
            }
            None => text.extend_from_slice(read.bytes.as_slice()),
        }
        at += u64::try_from(read.bytes.len()).unwrap_or(u64::MAX);
        if at == read.size {
            break;
        }
    }
    if hasher.finish() != *hash {
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "what the canvas's store holds as `{hash}` does not match its name: the disk spoiled it"
            ),
            "a content the agent put is mended by putting it again; one the person handed over, by their handing \
             it over again",
        ));
    }
    if let Some(file) = &file {
        file.sync_all().map_err(unwritten)?;
    }
    Ok(Ok((at, text)))
}

/// `canvas snapshot`: the picture the canvas takes of one of the session's boards, or of one item of it, for the
/// session that `--session` or `CANVAS_SESSION` names, written to the file `--out` names; and, in place of the
/// canvas's answer, which carries the picture, the file it was written to ([`SnapshotSaved`]), with what the picture
/// shows of each item for `--look` (canvas #82). A command line the request cannot be made from, or an `--out` no
/// file can be written to, is refused before any call.
fn snapshot(takes: &Takes, words: &Words, env: &Env) -> Result<Value, Refusal> {
    let asked = pictured(takes, words, env, words.flag("look"), true)?;
    let out = asked.out.ok_or_else(|| {
        Failure::new(
            Code::Internal,
            "`snapshot` came to its call without the file to write to",
            "this is a bug in this command line: report it with the command",
        )
    })?;
    picture(&asked.socket, asked.session, asked.request, &out)
}

/// `canvas look` (canvas #82): what a picture of one of the session's boards shows of each item, in words
/// ([`LookTaken`]). The canvas is asked for a `snapshot` with `look`, as `canvas snapshot --look` asks it, and the
/// picture it answers with is dropped unread: only a drawn board says where its items are.
fn look(takes: &Takes, words: &Words, env: &Env) -> Result<Value, Refusal> {
    let asked = pictured(takes, words, env, true, false)?;
    let board = id("board", words.argument(0))?;
    let result = ask(&asked.socket, &Call::new(asked.session, asked.request))?.into_result()?;
    let taken: SnapshotTaken = serde_json::from_value(result).map_err(unread_snapshot)?;
    // A canvas that reads `look` answers the items; one from before it refuses the call as one it cannot read.
    let items = taken.items.ok_or_else(|| {
        Failure::new(
            Code::Internal,
            "the canvas answered a snapshot with `look` without what it shows of the items",
            "this is a bug in the canvas: report it with the command",
        )
    })?;
    Ok(json!(LookTaken {
        board,
        revision: taken.revision,
        width: taken.width,
        height: taken.height,
        items,
    }))
}

/// What the words of `canvas snapshot` or `canvas look` ask the canvas for ([`pictured`]).
struct Pictured {
    /// The canvas's socket.
    socket: PathBuf,
    /// The session the call is for.
    session: Option<Id>,
    /// The `snapshot` request.
    request: Request,
    /// The file the picture is to be written to, for a command that writes one.
    out: Option<PathBuf>,
}

/// The `snapshot` request the words of `canvas snapshot` or `canvas look` ask for, with `look` or without, the
/// socket it goes to and its session; and for a command that writes its picture, as `with_out` says, the file
/// `--out` names, which it needs, checked before any call is made ([`writable`]). The board's state is asked for
/// first where `--at` or `--state` need it ([`moments`]). A look is of one picture, so with `look` two `--at` or
/// more are refused here.
fn pictured(
    takes: &Takes,
    words: &Words,
    env: &Env,
    look: bool,
    with_out: bool,
) -> Result<Pictured, Refusal> {
    let board = id("board", words.argument(0))?;
    let out = match with_out {
        true => Some(words.value("out").ok_or_else(|| {
            refused(
                takes,
                "`snapshot` needs --out, the file to write the PNG to".to_owned(),
            )
        })?),
        false => None,
    };
    let item = words
        .value("item")
        .map(|name| id("item", name))
        .transpose()?;
    let size = words.value("size").map(str::parse::<Size>).transpose()?;
    if let Some(size) = &size {
        size.check()?;
    }
    let ats = words
        .values("at")
        .iter()
        .map(|word| at(takes, word))
        .collect::<Result<Vec<_>, _>>()?;
    let named = named_values(takes, words.values("state"))?;
    if ats.len() > MAX_MOMENTS {
        return Err(refused(
            takes,
            format!(
                "`snapshot` draws at most {MAX_MOMENTS} moments, and was given {} --at",
                ats.len()
            ),
        )
        .into());
    }
    if look && ats.len() > 1 {
        return Err(refused(
            takes,
            format!(
                "--look says where one picture shows each item, and {} --at ask for a frame each",
                ats.len()
            ),
        )
        .into());
    }
    let full = words.flag("full");
    let out = out.map(|out| writable(out, "the snapshot")).transpose()?;
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    let request = Request::Snapshot {
        board: board.clone(),
        item: item.clone(),
        size,
        moments: None,
        full,
        look,
    };
    // Nothing is asked without a session, which the canvas would refuse the picture for.
    Call::new(session.clone(), request).require_session()?;
    let moments = moments(&socket, session.as_ref(), &board, ats, named)?;
    let request = Request::Snapshot {
        board,
        item,
        size,
        moments,
        full,
        look,
    };
    Ok(Pictured {
        socket,
        session,
        request,
        out,
    })
}

/// One `--at` of `canvas snapshot`: `<clock>=<beats>`, or bare `<beats>` for the board's one clock, `None` in place
/// of its name; the beats a finite number within [`MAX_BEATS`](symbios_canvas_protocol::clock::MAX_BEATS) either side
/// of 0.
fn at(takes: &Takes, word: &str) -> Result<(Option<Id>, f64), Failure> {
    let (clock, beats) = match word.split_once('=') {
        Some((clock, beats)) => (Some(id("clock", clock)?), beats),
        None => (None, word),
    };
    let beats = beats
        .parse::<f64>()
        .ok()
        .filter(|beats| beats.is_finite() && beats.abs() <= symbios_canvas_protocol::clock::MAX_BEATS)
        .ok_or_else(|| {
            refused(
                takes,
                format!(
                    "`--at {word}` gives no position: write --at <clock>=<beats> or --at <beats>, the beats a finite \
                     number from -1000000 to 1000000"
                ),
            )
        })?;
    Ok((clock, beats))
}

/// The moments `canvas snapshot` asks for: one for each `--at`, `ats`, its clock at its position, each with the values
/// of `--state`, `named`, in place, or with no `--at` one with those values alone; none with neither. The board on
/// `socket` is asked first with one [`Request::StateGet`] when it must be: for the types of the values, which are read
/// as `state set` reads them ([`typed`]), and for the name of its one clock, which a bare `--at` names. A name the
/// board does not declare is [`Code::NoSuchState`], every such name told, and a bare `--at` on a board of no clock or
/// of several is [`Code::BadArguments`], both before the picture is asked for; the canvas's refusal of the
/// `state_get` is passed on as it came.
fn moments(
    socket: &Path,
    session: Option<&Id>,
    board: &Id,
    ats: Vec<(Option<Id>, f64)>,
    named: Vec<(Id, String)>,
) -> Result<Option<Vec<Moment>>, Refusal> {
    if ats.is_empty() && named.is_empty() {
        return Ok(None);
    }
    let bare = ats.iter().any(|(clock, _)| clock.is_none());
    let read = if bare || !named.is_empty() {
        let get = Request::StateGet {
            board: board.clone(),
            names: Vec::new(),
        };
        let result = ask(socket, &Call::new(session.cloned(), get))?.into_result()?;
        Some(serde_json::from_value::<StateRead>(result).map_err(|error| {
            Failure::new(
                Code::Internal,
                format!("the canvas's answer to `state_get` does not read: {error}"),
                "this is a bug in the canvas or in this command line: report it with the command",
            )
        })?)
    } else {
        None
    };
    let state = match &read {
        Some(read) if !named.is_empty() => state_in_place(board, named, read)?,
        _ => State::new(),
    };
    let one_clock = || -> Result<Id, Failure> {
        let clocks: Vec<&Id> = read.iter().flat_map(|read| read.clocks.keys()).collect();
        match clocks[..] {
            [clock] => Ok(clock.clone()),
            [] => Err(Failure::new(
                Code::BadArguments,
                format!(
                    "board `{board}` declares no clock, and a bare --at names the board's one clock"
                ),
                "declare a clock in the board's document's `clocks`, or give no --at for a picture of now",
            )),
            _ => Err(Failure::new(
                Code::BadArguments,
                format!(
                    "board `{board}` declares {} clocks, `{}`, and a bare --at does not say which",
                    clocks.len(),
                    clocks
                        .iter()
                        .map(|clock| clock.as_str())
                        .collect::<Vec<_>>()
                        .join("`, `")
                ),
                format!("name the clock, such as --at {}=8", clocks[0]),
            )),
        }
    };
    let moments = if ats.is_empty() {
        vec![Moment {
            clocks: Default::default(),
            state,
        }]
    } else {
        ats.into_iter()
            .map(|(clock, beats)| {
                let clock = match clock {
                    Some(clock) => clock,
                    None => one_clock()?,
                };
                Ok(Moment {
                    clocks: [(clock, beats)].into(),
                    state: state.clone(),
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?
    };
    check_moments(&moments)?;
    Ok(Some(moments))
}

/// The values `named`, a command's `--state` words, to put in place in a picture of board `board`, each read as its
/// name's type as `state set` reads it ([`typed`]) by `read`, the canvas's answer to `state_get`; a name the board does
/// not declare is [`Code::NoSuchState`], every such name told.
pub(crate) fn state_in_place(
    board: &Id,
    named: Vec<(Id, String)>,
    read: &StateRead,
) -> Result<State, Failure> {
    let undeclared: Vec<String> = named
        .iter()
        .filter(|(name, _)| !read.state.contains_key(name))
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    if !undeclared.is_empty() {
        let message = match undeclared.as_slice() {
            [one] => format!("board `{board}` declares no {one} in its state"),
            many => format!(
                "board `{board}` declares none of {} in its state",
                many.join(", ")
            ),
        };
        return Err(Failure::new(
            Code::NoSuchState,
            message,
            format!("run `canvas state get {board}` for the names it declares"),
        ));
    }
    typed(named, &read.state)
}

/// The picture `request`, a `snapshot`, asks the canvas on `socket` for, written to `out` ([`write_whole`]); and, in
/// place of the canvas's answer, which carries the picture, the file it was written to ([`SnapshotSaved`]).
fn picture(
    socket: &Path,
    session: Option<Id>,
    request: Request,
    out: &Path,
) -> Result<Value, Refusal> {
    let result = ask(socket, &Call::new(session, request))?.into_result()?;
    let taken: SnapshotTaken = serde_json::from_value(result).map_err(unread_snapshot)?;
    write_whole(out, &taken.png.0)?;
    Ok(json!(SnapshotSaved {
        path: out.to_string_lossy().into_owned(),
        width: taken.width,
        height: taken.height,
        revision: taken.revision,
        drawn_at: taken.drawn_at,
        moments: taken.moments,
        frames: taken.frames,
        items: taken.items,
    }))
}

/// The failure of an answer to `snapshot` that does not read as one, for the `error` serde gave.
fn unread_snapshot(error: serde_json::Error) -> Failure {
    Failure::new(
        Code::Internal,
        format!("the canvas's answer to `snapshot` does not read: {error}"),
        "this is a bug in the canvas or in this command line: report it with the command",
    )
}

/// The file `out` names, as an absolute path, once `what`, such as "the snapshot", can be written there: its directory
/// is there, and it is no directory itself.
fn writable(out: &str, what: &str) -> Result<PathBuf, Failure> {
    let cannot = |why: &str| {
        Failure::new(
            Code::Io,
            format!("cannot write {what} to `{out}`: {why}"),
            "name a file in a directory that is there; a relative path starts in the directory the command runs in",
        )
    };
    if out.ends_with(std::path::MAIN_SEPARATOR) {
        return Err(cannot("it names a directory"));
    }
    let path = std::path::absolute(out).map_err(|error| cannot(&error.to_string()))?;
    if path.is_dir() {
        return Err(cannot("it is a directory"));
    }
    match path.parent() {
        Some(dir) if dir.is_dir() => Ok(path),
        _ => Err(cannot("its directory is not there")),
    }
}

/// Writes the picture `bytes`, a snapshot, to `path` whole ([`write_whole_as`]): the canvas keeps no copy of it.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    write_whole_as(
        path,
        bytes,
        "the snapshot",
        "check that the directory can be written to, then ask again: the canvas keeps no copy",
    )
}

/// Writes `bytes`, `what` such as "the snapshot", to `path` whole: to a file beside it first, which then takes its
/// name, so that the file is never seen half written, and one there already is replaced only by a whole one. A file
/// that cannot be written is told with `hint`.
pub(crate) fn write_whole_as(
    path: &Path,
    bytes: &[u8],
    what: &str,
    hint: &str,
) -> Result<(), Failure> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let beside = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let written = fs::write(&beside, bytes).and_then(|()| fs::rename(&beside, path));
    if written.is_err() {
        // INTENTIONAL: the file beside may never have been made; then there is nothing to clear away.
        let _ = fs::remove_file(&beside);
    }
    written.map_err(|error| {
        Failure::new(
            Code::Io,
            format!("could not write {what} to {}: {error}", path.display()),
            hint,
        )
    })
}

/// `canvas layout set`: the layout read from a file or stdin, its shape checked here, or with `--default` none,
/// for the session that `--session` or `CANVAS_SESSION` names, and the canvas's answer as it came.
fn layout(takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = id("board", words.argument(0))?;
    let layout = match (
        words.value("file"),
        words.flag("stdin"),
        words.flag("default"),
    ) {
        (Some(path), false, false) => content::layout(Some(path), env)?,
        (None, true, false) => content::layout(None, env)?,
        (None, false, true) => None,
        (None, false, false) => {
            return Err(refused(
                takes,
                "`layout set` needs the layout: --file <path> or --stdin, or --default for one column"
                    .to_owned(),
            ));
        }
        _ => {
            return Err(refused(
                takes,
                "`layout set` takes one of --file, --stdin and --default".to_owned(),
            ));
        }
    };
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    ask(
        &socket,
        &Call::new(session, Request::LayoutSet { board, layout }),
    )
}

/// The clock command, for the session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as it
/// came: `play`, `pause` or `toggle` the clock, or `seek` it to a number of beats, which must be finite and within
/// a million either way. A command line the request cannot be made from is refused before any call.
fn clock(takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = id("board", words.argument(0))?;
    let clock = id("clock", words.argument(1))?;
    let what = words.argument(2);
    let beats = words.arguments_from(3);
    let (transport, seek) = match (what, beats) {
        ("seek", [beats]) => {
            let read = beats.parse::<f64>().ok().filter(|beats| {
                beats.is_finite() && beats.abs() <= symbios_canvas_protocol::clock::MAX_BEATS
            });
            let Some(beats) = read else {
                return Err(refused(
                    takes,
                    format!(
                        "`{beats}` is no number of beats: a finite number from -1000000 to 1000000"
                    ),
                ));
            };
            (None, Some(beats))
        }
        ("seek", _) => {
            return Err(refused(
                takes,
                "`seek` takes one number of beats".to_owned(),
            ));
        }
        (what, []) => match Transport::named(what) {
            Some(transport) => (Some(transport), None),
            None => {
                return Err(refused(
                    takes,
                    format!("`{what}` is no clock command: play, pause, toggle or seek <beats>"),
                ));
            }
        },
        (what, _) => {
            return Err(refused(
                takes,
                format!("`{what}` takes nothing after it: only `seek` takes a number of beats"),
            ));
        }
    };
    let session = session(words, env)?;
    let request = Request::Clock {
        board,
        clock,
        transport,
        seek,
    };
    Call::new(session.clone(), request.clone()).require_session()?;
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// `canvas working` (canvas #79), for the session that `--session` or `CANVAS_SESSION` names, with the canvas's
/// answer as it came: the words, joined by a space, and `--secs`, how long the work is expected to take, checked here
/// as the canvas checks them; or `--done`, which takes the session's line back. A command line the request cannot be
/// made from is refused before any call.
fn working(takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let said = words.arguments_from(0).join(" ");
    let secs = words
        .value("secs")
        .map(|secs| {
            secs.parse::<u32>().map_err(|_| {
                refused(
                    takes,
                    format!(
                        "`--secs {secs}` is no number of seconds: a whole number from 1 to 3600"
                    ),
                )
            })
        })
        .transpose()?;
    let request = match (words.flag("done"), said.is_empty()) {
        (true, true) if secs.is_none() => Request::Working {
            words: None,
            secs: None,
        },
        (true, _) => {
            return Err(refused(
                takes,
                "`--done` takes the session's line back, and takes neither words nor `--secs`"
                    .to_owned(),
            ));
        }
        (false, true) => {
            return Err(refused(
                takes,
                "`working` needs what the agent works on, in a few words, or `--done` to take the line back"
                    .to_owned(),
            ));
        }
        (false, false) => {
            symbios_canvas_protocol::check_working(Some(&said), secs)?;
            Request::Working {
                words: Some(said),
                secs,
            }
        }
    };
    let session = session(words, env)?;
    Call::new(session.clone(), request.clone()).require_session()?;
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// A state command, for the session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as it came:
/// `state get` asks for the values of a board's state, every one or those named; `state set` sets values, given as
/// NAME=VALUE words, each read as the type of its name, which the canvas is asked for first ([`typed`]), or as a JSON
/// object read from a file or stdin and sent as typed ([`document::read_values`]). A command line the request cannot
/// be made from is refused before any call, and so is a value that does not read as its name's type.
fn state(on: OnState, takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = id("board", words.argument(0))?;
    let given = words.arguments_from(1);
    let session = session(words, env)?;
    let request = match on {
        OnState::Get => Request::StateGet {
            board,
            names: given
                .iter()
                .map(|word| id("name", word))
                .collect::<Result<_, _>>()?,
        },
        OnState::Set => {
            let from = match (given.is_empty(), words.value("file"), words.flag("stdin")) {
                (false, None, false) => None,
                (true, Some(path), false) => Some(Some(path)),
                (true, None, true) => Some(None),
                (true, None, false) => {
                    return Err(refused(
                        takes,
                        "`state set` needs the values: NAME=VALUE words, --file <path>, or --stdin"
                            .to_owned(),
                    ));
                }
                _ => {
                    return Err(refused(
                        takes,
                        "`state set` takes one of NAME=VALUE words, --file and --stdin".to_owned(),
                    ));
                }
            };
            let named = match from {
                None => named_values(takes, given)?,
                Some(_) => Vec::new(),
            };
            // Nothing is read or asked without a session, which the canvas would refuse the values for.
            let set = Request::StateSet {
                board: board.clone(),
                values: State::new(),
            };
            Call::new(session.clone(), set).require_session()?;
            let socket = socket_path(|name| env.var(name))?;
            let values = match from {
                Some(path) => document::read_values(path, env)?,
                None => {
                    let types = Request::StateGet {
                        board: board.clone(),
                        names: named.iter().map(|(name, _)| name.clone()).collect(),
                    };
                    let reply = ask(&socket, &Call::new(session.clone(), types))?;
                    let Answer::Done(result) = &reply.answer else {
                        return Ok(reply);
                    };
                    let read: StateRead =
                        serde_json::from_value(result.clone()).map_err(|error| {
                            Failure::new(
                                Code::Internal,
                                format!("the canvas's answer to `state_get` does not read: {error}"),
                                "this is a bug in the canvas or in this command line: report it with the command",
                            )
                        })?;
                    typed(named, &read.state)?
                }
            };
            return ask(
                &socket,
                &Call::new(session, Request::StateSet { board, values }),
            );
        }
    };
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// `canvas events`: one page of the session's events after `--since`, waiting up to `--wait` seconds for one, for the
/// session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as it came. A `--since` or a `--wait`
/// that is no whole number, and a `--wait` past [`MAX_WAIT_SECS`], are refused before any call.
fn events(takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let since = since(takes, words)?;
    let wait_secs = match words.value("wait") {
        Some(word) => {
            let wait = whole(word).ok_or_else(|| {
                refused(
                    takes,
                    format!("`--wait` is a number of seconds such as 100, not `{word}`"),
                )
            })?;
            u32::try_from(wait)
                .ok()
                .filter(|wait| *wait <= MAX_WAIT_SECS)
                .ok_or_else(|| {
                    refused(
                        takes,
                        format!(
                            "`--wait` is at most {MAX_WAIT_SECS} seconds, under the time an agent harness gives a \
                             command, and was given {wait}"
                        ),
                    )
                })?
        }
        None => 0,
    };
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    ask(
        &socket,
        &Call::new(
            session,
            Request::Events {
                since,
                wait_secs,
                peek: false,
                until: None,
            },
        ),
    )
}

/// `canvas wait` (canvas #78): the first of the session's events after `--since`, or else after the newest event the
/// session's agent was given, that is of `--board` and set off by `--by`, as a page of one event with the number to
/// read on from, read as [`answer_read`] reads, page after page of `events --wait` in this command line: no call waits
/// longer than a call may, and the command waits as long as it takes, or `--for` seconds at most, past which it prints
/// a page of no event. Each word is checked before any call.
fn wait(takes: &Takes, words: &Words, env: &Env) -> Result<Value, Refusal> {
    let started = Instant::now();
    let board = words
        .value("board")
        .map(|name| id("board", name))
        .transpose()?;
    let by = words
        .value("by")
        .map(|word| {
            By::ALL
                .into_iter()
                .find(|by| by.name() == word)
                .ok_or_else(|| {
                    let names: Vec<&str> = By::ALL.iter().map(|by| by.name()).collect();
                    refused(
                        takes,
                        format!("`--by` is one of {}, not `{word}`", names.join(", ")),
                    )
                })
        })
        .transpose()?;
    let limit = words
        .value("for")
        .map(|word| {
            whole(word)
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs)
                .ok_or_else(|| {
                    refused(
                        takes,
                        format!("`--for` is a number of seconds such as 600, not `{word}`"),
                    )
                })
        })
        .transpose()?;
    let given = words
        .value("since")
        .map(|_| since(takes, words))
        .transpose()?;
    let call = Call::new(
        session(words, env)?,
        Request::Events {
            since: 0,
            wait_secs: 0,
            peek: true,
            until: Some(0),
        },
    );
    let session = call.require_session()?.clone();
    let socket = socket_path(|name| env.var(name))?;
    let since = match given {
        Some(since) => since,
        None => listening(&socket, &session, true, "`canvas wait` without --since")?
            .map_or(0, |each| each.read),
    };
    let is_wanted = |event: &Value| {
        board
            .as_ref()
            .is_none_or(|board| event["board"] == board.as_str())
            && by.is_none_or(|by| event["by"] == by.name())
    };
    let left = || match limit {
        Some(limit) => (started + limit).saturating_duration_since(Instant::now()),
        None => Duration::MAX,
    };
    let (event, next) = answer_read(&socket, &session, left, since, is_wanted)?;
    let events = if event.is_null() {
        Vec::new()
    } else {
        vec![event]
    };
    Ok(json!({ "events": events, "next": next }))
}

/// How `session` listens, as the status of the canvas on `socket` says, or `None` when the canvas does not hold its
/// log; with `touch`, a log the canvas does not hold yet is touched first, with a peek that reads nothing, so that its
/// numbers are known. Refused by a canvas too old to say, for `needs`, what needs it.
pub(crate) fn listening(
    socket: &Path,
    session: &Id,
    touch: bool,
    needs: &str,
) -> Result<Option<Listening>, Refusal> {
    let found = listening_of(socket, session, needs)?;
    if found.is_some() || !touch {
        return Ok(found);
    }
    client::call(
        socket,
        &Call::new(
            Some(session.clone()),
            Request::Events {
                since: 0,
                wait_secs: 0,
                peek: true,
                until: Some(0),
            },
        ),
    )?
    .into_result()?;
    listening_of(socket, session, needs)
}

/// How `session` listens, as the status of the canvas on `socket` says, or `None` when its log is not held.
fn listening_of(socket: &Path, session: &Id, needs: &str) -> Result<Option<Listening>, Refusal> {
    let status = client::call(socket, &Call::new(None, Request::Status))?.into_result()?;
    client::check_protocol(&status)?;
    let Some(listening) = status.get("listening") else {
        return Err(Refusal::Made(Failure::new(
            Code::OlderCanvas,
            format!(
                "the running canvas is older than this command line, and its status does not say which sessions \
                 listen, which {needs} needs"
            ),
            known::restart_hint(),
        )));
    };
    let listening: Vec<Listening> = serde_json::from_value(listening.clone()).unwrap_or_default();
    Ok(listening.into_iter().find(|each| each.session == *session))
}

/// `--since`: the number of the last event seen, 0 when not given; one that is no whole number is refused.
pub(crate) fn since(takes: &Takes, words: &Words) -> Result<u64, Failure> {
    match words.value("since") {
        Some(word) => whole(word).ok_or_else(|| {
            refused(
                takes,
                format!(
                    "`--since` is the number of the last event seen, such as 41, as a page's `next` or an event's \
                     `seq` gives it, not `{word}`"
                ),
            )
        }),
        None => Ok(0),
    }
}

/// `canvas watch`: the session's events from after `--since` as they come, for the session that `--session` or
/// `CANVAS_SESSION` names. The canvas's answer and each event are written to `out` as they come, flushed; the line
/// that ends the watch is the output: the canvas's refusal as it came, or what a canvas that lacks `watch` lacks, the
/// last line of a watch that ended so, or `not_running` for one that ended with the canvas. A `--since` that is no
/// whole number is refused before any call.
fn watch(takes: &Takes, words: &Words, env: &Env, out: &mut dyn Write) -> Output {
    let call = match since(takes, words)
        .and_then(|since| Ok(Call::new(session(words, env)?, Request::Watch { since })))
    {
        Ok(call) => call,
        Err(failure) => return Output::Made(Answer::Failed(failure)),
    };
    let socket = match socket_path(|name| env.var(name)) {
        Ok(socket) => socket,
        Err(failure) => return Output::Made(Answer::Failed(failure)),
    };
    let mut printed = false;
    let mut print = |line: &str| {
        printed = true;
        writeln!(out, "{line}")?;
        out.flush()
    };
    match client::watch(&socket, &call, &mut print) {
        Ok(reply) => match &reply.answer {
            // Refused before any line: perhaps by a canvas from before `watch`.
            Answer::Failed(refusal) if !printed => match known::lacking(&socket, &call, refusal) {
                Some(lacking) => Output::Made(Answer::Failed(lacking)),
                None => Output::Passed(reply),
            },
            _ => Output::Passed(reply),
        },
        Err(failure) => Output::Made(Answer::Failed(failure)),
    }
}

/// A note command, for the session that `--session` or `CANVAS_SESSION` names, with the canvas's answer as it came:
/// `note add` writes a note of the agent's, `note list` lists the board's notes, and `note remove` removes one of the
/// agents'. A command line the request cannot be made from is refused before any call. A note's text is read only
/// once the session is known, as the canvas would refuse the note without one ([`note_text`]), and is then checked
/// with its place as the canvas checks a note's own shape first, in the same order ([`check_note`]), so that a note
/// the canvas would refuse for those is not sent; the board and what the note names, the canvas checks.
fn note(on: OnNote, takes: &Takes, words: &Words, env: &Env) -> Result<Reply, Failure> {
    let board = id("board", words.argument(0))?;
    let request = match on {
        OnNote::Add => {
            let item = words
                .value("item")
                .map(|name| id("item", name))
                .transpose()?;
            let point = words
                .value("point")
                .map(|word| {
                    pixel(word).ok_or_else(|| {
                        refused(
                            takes,
                            format!(
                                "`--point` is a pixel of the image, x,y in its own pixels such as 240,160, not \
                                 `{word}`"
                            ),
                        )
                    })
                })
                .transpose()?;
            let at = words
                .value("at")
                .map(|word| {
                    let at = spot(word).ok_or_else(|| {
                        refused(
                            takes,
                            format!(
                                "`--at` is a point of the scene, x,y,z in metres such as 0.5,1,-0.25, not `{word}`"
                            ),
                        )
                    })?;
                    match at
                        .iter()
                        .find(|number| number.abs() > symbios_canvas_protocol::scene::MAX_SCENE_NUMBER)
                    {
                        Some(number) => Err(Failure::new(
                            Code::BadArguments,
                            format!(
                                "`--at` holds {number}, and a point of a scene is at most 1,000,000 in magnitude on \
                                 each axis"
                            ),
                            "give the point in metres, in the space of --node or of the scene, as a `send` event's \
                             `at` or `point` gives one",
                        )),
                        None => Ok(at),
                    }
                })
                .transpose()?;
            let node = words
                .value("node")
                .map(|name| id("node", name))
                .transpose()?;
            let to = words
                .value("to")
                .map(|word| {
                    whole(word).ok_or_else(|| {
                        refused(
                            takes,
                            format!(
                                "`--to` is the number of the note this one answers, such as 1, as `note list` \
                                 gives it, not `{word}`"
                            ),
                        )
                    })
                })
                .transpose()?;
            let path = match source(takes, words)? {
                Source::File(path) => Some(path),
                Source::Stdin => None,
                Source::Hash(_) => {
                    return Err(refused(
                        takes,
                        "`note add` reads its text, and names none by its hash".to_owned(),
                    ));
                }
            };
            let add = |text: String| Request::NoteAdd {
                board: board.clone(),
                text,
                item: item.clone(),
                point,
                at,
                node: node.clone(),
                to,
            };
            let session = session(words, env)?;
            Call::new(session.clone(), add(String::new())).require_session()?;
            let socket = socket_path(|name| env.var(name))?;
            let text = note_text(path, env)?;
            let place = NotePlace {
                item: item.as_ref(),
                point,
                at,
                node: node.as_ref(),
            };
            check_note(&text, place, to)?;
            return ask(&socket, &Call::new(session, add(text)));
        }
        OnNote::List => Request::NoteList { board },
        OnNote::Remove => {
            let word = words.argument(1);
            let note = whole(word).ok_or_else(|| {
                refused(
                    takes,
                    format!(
                        "`<n>` is the number of a note, such as 2, as `note list` gives it, not `{word}`"
                    ),
                )
            })?;
            Request::NoteRemove { board, note }
        }
    };
    let session = session(words, env)?;
    let socket = socket_path(|name| env.var(name))?;
    ask(&socket, &Call::new(session, request))
}

/// A note's text, read from the file at `path` or from stdin, as written: in UTF-8, and no longer than a call may
/// carry, past which reading stops. Whether it is blank or past its own cap, [`check_note`] says after.
fn note_text(path: Option<&str>, env: &Env) -> Result<String, Failure> {
    let (bytes, from) = content::read_up_to(path, MAX_SMALL_LINE_BYTES, env)?;
    if bytes.len() > MAX_SMALL_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("{from} holds more than the {MAX_NOTE_BYTES} bytes a note's text may hold"),
            "write a shorter note: a note is a remark, and a longer text is an item of the board",
        ));
    }
    String::from_utf8(bytes).map_err(|error| {
        Failure::new(
            Code::BadContent,
            format!("the note's text in {from} is not UTF-8: {error}"),
            "convert it to UTF-8 first, such as with iconv",
        )
    })
}

/// `canvas say`: a line of the agent's added to a feed of one of the session's boards, for the session that
/// `--session` or `CANVAS_SESSION` names, with the canvas's answer as it came; with `--wait`, the answer with `reply`
/// added ([`say_waiting`]). A command line the request cannot be made from is refused before any call; the words are
/// read only once the session is known, as the canvas would refuse the line without one ([`said_spans`]), and are
/// checked as the canvas checks a line's own shape first ([`check_say`]), so that a line it would refuse for that is
/// not sent. Without `--item`, the board's only feed is asked for ([`only_feed`]); the board and the feed, the canvas
/// checks.
fn say(takes: &Takes, words: &Words, env: &Env) -> Output {
    match say_waiting(takes, words, env) {
        Ok(output) => output,
        Err(refusal) => Output::from(Err(refusal)),
    }
}

/// What [`say`] prints, or the refusal it prints. With `--wait`, the person's reply is waited for from where the
/// canvas says the session's log stood as it made the entry, the answer's `since`, up to `--wait` seconds from the
/// command's start, as `canvas ask --wait` waits ([`answer_read`]): the first `chat` event of that board and feed by
/// the person or the stand-in, not blank, after the agent's line, so that a line the person sent before it, even while
/// it was being sent, is none, and so is a line of a board of that name that was removed. Its entry must also come
/// after the agent's line. The reading moves nothing on for the agent: the events stay for `canvas events`, and those
/// read past stay unread on the person's board; the reply is given to the agent, as the command prints it.
fn say_waiting(takes: &Takes, words: &Words, env: &Env) -> Result<Output, Refusal> {
    let started = Instant::now();
    let board = id("board", words.argument(0))?;
    let item = words
        .value("item")
        .map(|name| id("item", name))
        .transpose()?;
    let wait = words
        .value("wait")
        .map(|word| {
            whole(word)
                .and_then(|secs| u32::try_from(secs).ok())
                .filter(|secs| (1..=MAX_WAIT_SECS).contains(secs))
                .ok_or_else(|| {
                    refused(
                        takes,
                        format!(
                            "`--wait` is a number of seconds from 1 to {MAX_WAIT_SECS}, under the time an agent \
                             harness gives a command, not `{word}`"
                        ),
                    )
                })
        })
        .transpose()?;
    let path = match source(takes, words)? {
        Source::File(path) => Some(path),
        Source::Stdin => None,
        Source::Hash(_) => {
            return Err(refused(
                takes,
                "`say` reads its words, and names none by a hash".to_owned(),
            )
            .into());
        }
    };
    let line = |item: Id, spans: Vec<Span>| Request::Say {
        board: board.clone(),
        item,
        spans,
    };
    let session = session(words, env)?;
    let session = Call::new(session, line(board.clone(), Vec::new()))
        .require_session()?
        .clone();
    let socket = socket_path(|name| env.var(name))?;
    let spans = said_spans(path, words.flag("spans"), env)?;
    check_say(&spans)?;
    let item = match item {
        Some(item) => item,
        None => only_feed(&socket, &session, &board)?,
    };
    let reply = ask(
        &socket,
        &Call::new(Some(session.clone()), line(item.clone(), spans)),
    )?;
    let Some(secs) = wait else {
        return Ok(Output::Passed(reply));
    };
    let mut result = reply.into_result()?;
    let entry = result["entry"].as_u64();
    let since = result["since"].as_u64().ok_or_else(|| {
        Failure::new(
            Code::Internal,
            format!(
                "the line is said, in the feed `{item}` of board `{board}`, and the canvas's answer says no `since` \
                 to wait for the person's reply from"
            ),
            "read the person's reply with `canvas events`; a canvas of this build answers `since`",
        )
    })?;
    let until = started + Duration::from_secs(secs.into());
    let is_reply = |event: &Value| {
        event["board"] == board.as_str()
            && event["kind"] == "chat"
            && [By::Person, By::StandIn]
                .iter()
                .any(|by| event["by"] == by.name())
            && event["payload"]["item"] == item.as_str()
            && event["payload"]["entry"]
                .as_u64()
                .is_some_and(|theirs| entry.is_none_or(|ours| theirs > ours))
            && event["payload"]["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
    };
    let answer = answer_read(
        &socket,
        &session,
        || until.saturating_duration_since(Instant::now()),
        since,
        is_reply,
    )
    .map_err(|refusal| {
        let (Refusal::Made(failure) | Refusal::Passed { failure, .. }) = refusal;
        Refusal::Made(Failure {
            message: format!(
                "the line is said, in the feed `{item}` of board `{board}`, and waiting for the person's reply failed: \
                 {}",
                failure.message
            ),
            ..failure
        })
    })?;
    if let Value::Object(fields) = &mut result {
        let (reply, next) = answer;
        fields.insert("reply".to_owned(), reply);
        fields.insert("next".to_owned(), next.into());
    }
    Ok(Output::Made(Answer::Done(result)))
}

/// The spans of a line, read from the file at `path` or from stdin, in UTF-8 and no longer than a call may carry:
/// with `spans`, a JSON array of spans; without, the text as one plain span, without the one line end, `\n` or
/// `\r\n`, it may end with, as a file written by an editor or `echo` does. Whether they fit a line, [`check_say`]
/// says after.
fn said_spans(path: Option<&str>, spans: bool, env: &Env) -> Result<Vec<Span>, Failure> {
    let (bytes, from) = content::read_up_to(path, MAX_SMALL_LINE_BYTES, env)?;
    if bytes.len() > MAX_SMALL_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("{from} holds more than a line can: at most {MAX_SAY_BYTES} bytes of words"),
            "say less in one line: a longer text goes on an item of the board, which the line can name",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|error| {
        Failure::new(
            Code::BadContent,
            format!("the line in {from} is not UTF-8: {error}"),
            "convert it to UTF-8 first, such as with iconv",
        )
    })?;
    if spans {
        return serde_json::from_str(&text).map_err(|error| {
            Failure::new(
                Code::BadContent,
                format!("the spans in {from} do not read as a JSON array of spans: {error}"),
                "give spans as a styled text's, such as [{\"text\": \"Done\", \"strong\": true}], or leave out \
                 --spans to send plain text",
            )
        });
    }
    let text = text
        .strip_suffix('\n')
        .map(|text| text.strip_suffix('\r').unwrap_or(text))
        .unwrap_or(&text);
    Ok(vec![Span::plain(text)])
}

/// The id of the only feed of `board`, as `board_get` gives the board to `session`: a board with no feed, or with
/// several, is [`Code::BadArguments`], which names its feeds. The canvas's refusal of the `board_get` is passed on.
fn only_feed(socket: &Path, session: &Id, board: &Id) -> Result<Id, Refusal> {
    let request = Request::BoardGet {
        board: board.clone(),
        revision: None,
    };
    let got = ask(socket, &Call::new(Some(session.clone()), request))?.into_result()?;
    let feeds: Vec<&str> = got["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["content"]["kind"] == "feed")
        .filter_map(|item| item["id"].as_str())
        .collect();
    match feeds[..] {
        [feed] => Ok(id("item", feed)?),
        [] => Err(Failure::new(
            Code::BadArguments,
            format!("board `{board}` has no feed, and `say` adds a line to one"),
            format!(
                "make the board a chat with `canvas chat {board}`, or put an item of the kind `feed` on it and \
                 name it with --item"
            ),
        )
        .into()),
        _ => Err(Failure::new(
            Code::BadArguments,
            format!(
                "board `{board}` has {} feeds, `{}`, and `say` was not told which",
                feeds.len(),
                feeds.join("`, `")
            ),
            format!("name the feed with --item, such as --item {}", feeds[0]),
        )
        .into()),
    }
}

/// A point of a scene written `x,y,z`, each a finite number such as `0.5`, `-1` or `2e-3`, as JSON would carry it.
fn spot(word: &str) -> Option<[f64; 3]> {
    let mut parts = word.split(',');
    let mut number = || {
        parts
            .next()
            .and_then(|part| part.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite())
    };
    let spot = [number()?, number()?, number()?];
    parts.next().is_none().then_some(spot)
}

/// A pixel written `x,y`, each a whole number in digits only, such as `240,160`.
fn pixel(word: &str) -> Option<[u32; 2]> {
    let (x, y) = word.split_once(',')?;
    let number = |part: &str| whole(part).and_then(|number| u32::try_from(number).ok());
    Some([number(x)?, number(y)?])
}

/// A whole number written in digits only, as `parse` would take `+3` as well.
pub(crate) fn whole(word: &str) -> Option<u64> {
    word.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| word.parse().ok())
        .flatten()
}

/// The NAME=VALUE words of a `state set`, each name an id given once, with its value's word as written: everything
/// after the first `=`.
pub(crate) fn named_values(takes: &Takes, words: &[String]) -> Result<Vec<(Id, String)>, Failure> {
    let mut named: Vec<(Id, String)> = Vec::with_capacity(words.len());
    for word in words {
        let Some((name, value)) = word.split_once('=') else {
            return Err(refused(
                takes,
                format!("`{word}` gives no value: write each as NAME=VALUE, such as bpm=120"),
            ));
        };
        let name = id("name", name)?;
        if named.iter().any(|(given, _)| *given == name) {
            return Err(refused(takes, format!("`{name}` is given twice")));
        }
        named.push((name, value.to_owned()));
    }
    Ok(named)
}

/// Each NAME=VALUE word's value read as the type of its name, as `declared`, the board's values now, have it: a
/// number as a finite number, true or false as `true` or `false`, and text as written. A value that does not read as
/// its type, or past its caps, is refused before it is sent, with its name and its type.
fn typed(named: Vec<(Id, String)>, declared: &State) -> Result<State, Failure> {
    let mut values = State::new();
    for (name, word) in named {
        let Some(now) = declared.get(&name) else {
            return Err(Failure::new(
                Code::Internal,
                format!(
                    "the canvas's answer to `state_get` lacks `{name}`, which it was asked for"
                ),
                "this is a bug in the canvas or in this command line: report it with the command",
            ));
        };
        let not_of_type = |wanted: &str| {
            Failure::new(
                Code::BadArguments,
                format!(
                    "`{name}` is {}, and `{word}` is not",
                    now.type_of().a_value()
                ),
                format!(
                    "write {wanted}: a name keeps the type of the starting value its document declares, and `canvas \
                     state get` prints the values with their types"
                ),
            )
        };
        let value = match now.type_of() {
            StateType::Number => word
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .map(StateValue::Number)
                .ok_or_else(|| not_of_type("a number such as 120 or 0.5"))?,
            StateType::Bool => match word.as_str() {
                "true" => StateValue::Bool(true),
                "false" => StateValue::Bool(false),
                _ => return Err(not_of_type("true or false")),
            },
            StateType::Text => StateValue::Text(word.clone()),
        };
        value.check(name.as_str())?;
        values.insert(name, value);
    }
    Ok(values)
}

/// The agent session a board command acts for: `--session`, or else a `CANVAS_SESSION` that is set, or none,
/// which the canvas refuses for a request that needs one.
pub(crate) fn session(words: &Words, env: &Env) -> Result<Option<Id>, Failure> {
    let named = match words.value(SESSION) {
        Some(name) => Some(name.to_owned()),
        None => env
            .var("CANVAS_SESSION")
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty()),
    };
    named.map(|name| id("session", &name)).transpose()
}

/// The commands this build has: every one, or those whose name begins with the words `named`, such as `board` or
/// `board new`. Several are an index, each by its name, usage and example, so that no help is long unless asked for
/// (canvas #76); one, or every one with `--all`, comes whole, with what it does.
///
/// Every one comes with the kit, `kit`, when `env` has a place for one (canvas #80): its directory, and its scripts,
/// each with the line it prints for `--describe` ([`scripts::listed`]). A name no command has is the kit's script of
/// that name, when it holds one ([`scripts::help_of`]).
fn help(named: &[&str], env: &Env) -> Answer {
    let all = named.contains(&"--all");
    let named: Vec<&str> = named
        .iter()
        .copied()
        .filter(|word| *word != "--all")
        .collect();
    let found: Vec<&Command> = COMMANDS
        .iter()
        .filter(|command| {
            let name: Vec<&str> = command.takes.name.split(' ').collect();
            named.len() <= name.len() && named.iter().zip(&name).all(|(word, part)| word == part)
        })
        .collect();
    if found.is_empty() {
        let script = match named[..] {
            [name] => scripts::help_of(name, env),
            _ => Ok(None),
        };
        return match script {
            Ok(Some(script)) => Answer::Done(json!({
                "program": "canvas",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
                "commands": [script],
            })),
            Ok(None) => Answer::Failed(Failure::new(
                Code::UnknownCommand,
                format!("this canvas has no command `{}`", named.join(" ")),
                "run `canvas help` for the commands it has",
            )),
            Err(failure) => Answer::Failed(failure),
        };
    }
    // One command, or --all, in full; otherwise an index, so that no help is long unless asked for (canvas #76).
    let whole = all || found.len() == 1;
    let commands: Vec<Value> = found
        .iter()
        .map(|command| {
            let mut said = json!({
                "name": command.takes.name,
                "usage": command.takes.usage,
                "example": command.example,
            });
            if whole {
                said["does"] = json!(command.does);
            }
            said
        })
        .collect();
    let mut printed = json!({
        "program": "canvas",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": PROTOCOL_VERSION,
        "session": "a board command acts for the agent session that --session or CANVAS_SESSION names",
        "commands": commands,
    });
    if !whole {
        printed["more"] = json!(
            "`canvas help <command>` says what one does, such as `canvas help board apply`, and `canvas help \
             --all` every command's whole text; `canvas kinds` lists the kinds of item"
        );
    }
    // The kit's scripts come with every command, not with one command or a group.
    if named.is_empty()
        && let Some(kit) = scripts::listed(env, built_in)
    {
        printed["kit"] = kit;
    }
    Answer::Done(printed)
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::action::bindable_key_names;
    use symbios_canvas_protocol::describe;

    use super::*;
    use crate::client::tests::{TestDir, stand_in};
    use crate::known::tests::{canvas_by_command, described, lesser};

    fn args(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    fn failure(output: &Output) -> &Failure {
        match output.answer() {
            Answer::Failed(failure) => failure,
            Answer::Done(result) => panic!("done: {result}"),
        }
    }

    #[test]
    fn no_self_describing_command_prints_more_than_about_10_000_bytes_unless_asked_for_everything()
    {
        let printed = |line: &[String]| run(line, &Env::default()).line().unwrap().len();
        let mut lines = vec![args(&["help"]), args(&["kinds"])];
        lines.extend(COMMANDS.iter().map(|command| {
            ["help"]
                .into_iter()
                .chain(command.takes.name.split(' '))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        }));
        lines.extend(Content::KINDS.iter().map(|kind| args(&["kinds", kind])));
        lines.extend(
            content::PARTS
                .iter()
                .map(|(part, _)| args(&["kinds", part])),
        );
        for line in &lines {
            let bytes = printed(line);
            // A scene's fields alone, its nodes, the grown ones among them, and its camera, are some 11,000 bytes,
            // which whoever puts one needs whole: it is the one kind past the line.
            let most = if line == &args(&["kinds", "scene"]) {
                16_000
            } else {
                10_000
            };
            assert!(bytes <= most, "{line:?} prints {bytes} bytes");
        }
        assert!(printed(&args(&["help", "--all"])) > 10_000);
        assert!(printed(&args(&["kinds", "--all"])) > 10_000);
    }

    #[test]
    fn help_and_no_command_both_list_every_command() {
        for line in [args(&[]), args(&["help"]), args(&["--help"]), args(&["-h"])] {
            let output = run(&line, &Env::default());
            let Answer::Done(result) = output.answer() else {
                panic!("{line:?} did not answer with the help");
            };
            assert_eq!(result["program"], "canvas");
            assert_eq!(result["protocol"], PROTOCOL_VERSION);
            let names: Vec<&str> = result["commands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|command| command["name"].as_str().unwrap())
                .collect();
            assert_eq!(
                names,
                [
                    "help",
                    "start",
                    "status",
                    "stop",
                    "restart",
                    "show",
                    "ask",
                    "code",
                    "diff",
                    "chat",
                    "chart",
                    "slides",
                    "compare",
                    "guitar chord",
                    "guitar scale",
                    "guitar circle",
                    "guitar progression",
                    "guitar metronome",
                    "guitar quiz",
                    "board new",
                    "board apply",
                    "board patch",
                    "board list",
                    "board get",
                    "board remove",
                    "board show",
                    "item put",
                    "item remove",
                    "layout set",
                    "state get",
                    "state set",
                    "clock",
                    "content put",
                    "content has",
                    "content get",
                    "snapshot",
                    "look",
                    "export",
                    "events",
                    "wait",
                    "watch",
                    "note add",
                    "note list",
                    "note remove",
                    "say",
                    "working",
                    "kinds",
                    "mcp"
                ]
            );
            let commands = result["commands"].as_array().unwrap();
            assert!(
                commands
                    .iter()
                    .all(|command| command.get("does").is_none() && command["usage"].is_string()),
                "an index, each by its name, usage and example"
            );
            assert!(
                result["more"]
                    .as_str()
                    .unwrap()
                    .contains("canvas help --all")
            );
        }
        let whole = run(&args(&["help", "--all"]), &Env::default());
        let Answer::Done(whole) = whole.answer() else {
            panic!("help --all did not answer");
        };
        let commands = whole["commands"].as_array().unwrap();
        assert_eq!(commands.len(), COMMANDS.len());
        assert!(commands.iter().all(|command| command["does"].is_string()));
        assert_eq!(whole.get("more"), None);
    }

    #[test]
    fn a_group_without_one_of_its_commands_names_the_ones_it_has() {
        for (line, says) in [
            (
                &["board"][..],
                "`board` needs one of: new, apply, patch, list, get, remove, show",
            ),
            (&["board", "frob"][..], "no command `board frob`"),
        ] {
            let output = run(&args(line), &Env::default());
            let failure = failure(&output);
            assert_eq!(failure.code, Code::UnknownCommand, "{line:?}");
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(
                failure.hint.contains("new, apply, patch, list"),
                "{}",
                failure.hint
            );
        }
    }

    #[test]
    fn a_board_command_sends_its_request_for_the_session_and_prints_the_answer_as_it_came() {
        let dir = TestDir::new("board-new");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": true, "result": {"board": "plan", "revision": 1, "created": true}}"#;
        let canvas = stand_in(&socket, line);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s9".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "board",
                "new",
                "plan",
                "--title",
                "The plan",
                "--session",
                "s1",
            ]),
            &env,
        );

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(
            sent,
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "board_new", "board": "plan", "title": "The plan"}}),
            "--session wins over CANVAS_SESSION"
        );
        assert_eq!(output.line().unwrap(), line);
    }

    #[test]
    fn board_apply_sends_only_what_the_store_lacks_and_then_the_board_in_one_call() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = TestDir::new("board-apply");
        let socket = dir.join("c.sock");
        let figure = dir.join("figure.png");
        let bytes = b"\x89PNG\r\n\x1a\nthe figure";
        std::fs::write(&figure, bytes).unwrap();
        let document = dir.join("review.json");
        std::fs::write(
            &document,
            format!(
                r#"{{"title": "Review", "items": [{{"id": "fig", "content": {{"kind": "image", "file": "{}"}}}}, {{"id": "note", "content": {{"kind": "text", "text": "hi"}}}}]}}"#,
                figure.display()
            ),
        )
        .unwrap();
        let hash = ContentHash::of(bytes).to_string();
        let asked = Arc::new(AtomicUsize::new(0));
        let answers_hash = hash.clone();
        // The store lacks the figure the first time it is asked, and holds it from then on.
        let canvas = canvas_by_command(&socket, 5, move |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "content_has" if asked.fetch_add(1, Ordering::SeqCst) == 0 => {
                    json!({"lacking": [answers_hash]})
                }
                "content_has" => json!({"lacking": []}),
                "content_put" => json!({"hash": answers_hash, "size": 18}),
                "board_apply" => {
                    json!({"board": "review", "revision": 1, "created": true, "changed": true})
                }
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let line = args(&[
            "board",
            "apply",
            "review",
            "--file",
            document.to_str().unwrap(),
        ]);

        let first = run(&line, &env);
        let again = run(&line, &env);

        let calls = canvas.join().unwrap();
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "content_has",
                "content_put",
                "board_apply",
                "content_has",
                "board_apply"
            ],
            "the figure travels once"
        );
        assert!(first.is_ok() && again.is_ok());
        assert_eq!(calls[0]["request"]["hashes"], json!([hash]));
        assert_eq!(calls[0].get("session"), None, "the store is no session's");
        let put: Bytes = serde_json::from_value(calls[1]["request"]["bytes"].clone()).unwrap();
        assert_eq!(put.as_slice(), bytes);
        assert_eq!(
            calls[2],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "board_apply",
                "board": "review",
                "title": "Review",
                "items": [
                    {"id": "fig", "content": {"kind": "image", "hash": hash}},
                    {"id": "note", "content": {"kind": "text", "text": "hi"}}
                ]
            }})
        );
        assert_eq!(calls[4], calls[2], "the same call again");
    }

    #[test]
    fn a_document_with_problems_sends_nothing_and_says_each_with_its_place() {
        let dir = TestDir::new("board-apply-problems");
        let document = dir.join("review.json");
        std::fs::write(
            &document,
            r#"{"items": [{"id": "fig", "content": {"kind": "image", "file": "/no/such/figure.png"}}]}"#,
        )
        .unwrap();
        // No canvas listens: a document with problems is refused before any call.
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("nobody.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "board",
                "apply",
                "review",
                "--file",
                document.to_str().unwrap(),
            ]),
            &env,
        );

        let failure = failure(&output);
        assert_eq!(failure.code, Code::BadDocument);
        assert_eq!(
            (failure.problems[0].at.as_str(), failure.problems[0].code),
            ("items[0]", Code::Io)
        );
        assert!(
            failure.message.contains("/no/such/figure.png"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn a_document_without_a_session_sends_nothing_and_is_refused_as_the_canvas_refuses_it() {
        let dir = TestDir::new("board-apply-session");
        let figure = dir.join("figure.png");
        std::fs::write(&figure, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        let document = dir.join("review.json");
        std::fs::write(
            &document,
            format!(
                r#"{{"items": [{{"id": "fig", "content": {{"kind": "image", "file": "{}"}}}}]}}"#,
                figure.display()
            ),
        )
        .unwrap();
        // No canvas listens, and no session is named: the file is never sent, nor the board.
        let env = Env::new(
            [("CANVAS_SOCKET", dir.join("nobody.sock").into_os_string())],
            None,
        );

        let output = run(
            &args(&[
                "board",
                "apply",
                "review",
                "--file",
                document.to_str().unwrap(),
            ]),
            &env,
        );

        let failure = failure(&output);
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::SessionRequired,
                "`board_apply` needs a session, and the request names none"
            )
        );
    }

    #[test]
    fn board_patch_sends_only_what_the_store_lacks_and_then_the_patch_in_one_call() {
        let dir = TestDir::new("board-patch");
        let socket = dir.join("c.sock");
        let figure = dir.join("next.png");
        let bytes = b"\x89PNG\r\n\x1a\nthe next figure";
        std::fs::write(&figure, bytes).unwrap();
        let hash = ContentHash::of(bytes).to_string();
        let with_file = dir.join("patch.json");
        std::fs::write(
            &with_file,
            format!(
                r#"[{{"put": {{"id": "next", "content": {{"kind": "image", "file": "{}"}}}}}}, {{"set": {{"item": "after", "caption": "0.26.3"}}}}]"#,
                figure.display()
            ),
        )
        .unwrap();
        // The request's own shape, without its command and board, reads too.
        let caption = dir.join("caption.json");
        std::fs::write(
            &caption,
            r#"{"changes": [{"set": {"item": "after", "caption": "0.26.4"}}]}"#,
        )
        .unwrap();
        let answers_hash = hash.clone();
        let canvas = canvas_by_command(&socket, 4, move |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "content_has" => json!({"lacking": [answers_hash]}),
                "content_put" => json!({"hash": answers_hash, "size": 23}),
                "board_patch" => json!({"board": "review", "revision": 2, "changed": true}),
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let patch = |file: &std::path::Path| {
            run(
                &args(&["board", "patch", "review", "--file", file.to_str().unwrap()]),
                &env,
            )
        };

        let first = patch(&with_file);
        let second = patch(&caption);

        let calls = canvas.join().unwrap();
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            ["content_has", "content_put", "board_patch", "board_patch"],
            "a patch that names no file is one call"
        );
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(
            calls[2],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "board_patch",
                "board": "review",
                "changes": [
                    {"put": {"id": "next", "content": {"kind": "image", "hash": hash}}},
                    {"set": {"item": "after", "caption": "0.26.3"}}
                ]
            }})
        );
        assert_eq!(
            calls[3]["request"]["changes"],
            json!([{"set": {"item": "after", "caption": "0.26.4"}}])
        );
    }

    #[test]
    fn a_patch_with_problems_or_without_a_session_sends_nothing() {
        let dir = TestDir::new("board-patch-refused");
        let with_problems = dir.join("problems.json");
        std::fs::write(
            &with_problems,
            r#"[{"put": {"id": "fig", "content": {"kind": "image", "file": "/no/such/figure.png"}}}, {"set": {"item": "fig"}}]"#,
        )
        .unwrap();
        let fine = dir.join("fine.json");
        std::fs::write(&fine, r#"[{"remove": "fig"}]"#).unwrap();
        // No canvas listens: each is refused before any call.
        let socket = dir.join("nobody.sock").into_os_string();
        let session = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let none = Env::new([("CANVAS_SOCKET", socket)], None);
        let patch = |file: &std::path::Path, env: &Env| {
            run(
                &args(&["board", "patch", "review", "--file", file.to_str().unwrap()]),
                env,
            )
        };

        let problems = patch(&with_problems, &session);
        let sessionless = patch(&fine, &none);
        let by_hash = run(
            &args(&["board", "patch", "review", "--hash", "x"]),
            &session,
        );

        let problems = failure(&problems);
        assert_eq!(problems.code, Code::BadDocument);
        let found: Vec<(&str, Code)> = problems
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            found,
            [("changes[0]", Code::Io), ("changes[1]", Code::BadDocument)]
        );
        assert!(
            problems.message.starts_with("the patch has 2 problems"),
            "{}",
            problems.message
        );
        assert_eq!(
            (
                failure(&sessionless).code,
                failure(&sessionless).message.as_str()
            ),
            (
                Code::SessionRequired,
                "`board_patch` needs a session, and the request names none"
            )
        );
        assert_eq!(failure(&by_hash).code, Code::BadArguments);
    }

    #[test]
    fn the_session_comes_from_canvas_session_when_no_option_names_one() {
        let dir = TestDir::new("board-list");
        let socket = dir.join("c.sock");
        let canvas = stand_in(&socket, r#"{"ok": true, "result": {"boards": []}}"#);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s2".into()),
            ],
            None,
        );

        let output = run(&args(&["board", "list"]), &env);

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(sent["session"], "s2");
        assert_eq!(sent["request"], json!({"command": "board_list"}));
        assert!(output.is_ok());
    }

    #[test]
    fn a_search_goes_as_written_and_one_too_long_is_refused_before_it_is_sent() {
        let dir = TestDir::new("board-list-search");
        let socket = dir.join("c.sock");
        let canvas = stand_in(&socket, r#"{"ok": true, "result": {"boards": []}}"#);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "hub".into()),
            ],
            None,
        );
        let too_long = "a".repeat(symbios_canvas_protocol::MAX_SEARCH_BYTES + 1);

        let output = run(&args(&["board", "list", "--search", "Hair  shine"]), &env);
        let refused = run(&args(&["board", "list", "--search", &too_long]), &env);

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(
            sent["request"],
            json!({"command": "board_list", "search": "Hair  shine"})
        );
        assert!(output.is_ok());
        assert_eq!(failure(&refused).code, Code::TooLarge);
    }

    #[test]
    fn every_sessions_boards_are_listed_whatever_canvas_session_holds() {
        let dir = TestDir::new("board-list-all");
        let socket = dir.join("c.sock");
        let canvas = stand_in(&socket, r#"{"ok": true, "result": {"boards": []}}"#);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "a/b".into()),
            ],
            None,
        );

        let output = run(&args(&["board", "list", "--all"]), &env);

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(sent.get("session"), None);
        assert_eq!(
            sent["request"],
            json!({"command": "board_list", "all": true})
        );
        assert!(output.is_ok());
    }

    #[test]
    fn help_after_a_command_or_a_name_after_help_prints_only_those_commands() {
        let names = |line: &[&str]| -> Vec<String> {
            let output = run(&args(line), &Env::default());
            let Answer::Done(result) = output.answer() else {
                panic!("{line:?}: {:?}", output.answer());
            };
            result["commands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|command| command["name"].as_str().unwrap().to_owned())
                .collect()
        };

        assert_eq!(names(&["board", "new", "-h"]), ["board new"]);
        assert_eq!(
            names(&["board", "get", "plan", "--revision", "3", "--help"]),
            ["board get"]
        );
        assert_eq!(names(&["help", "board", "list"]), ["board list"]);
        let one = run(&args(&["help", "board", "list"]), &Env::default());
        let Answer::Done(one) = one.answer() else {
            panic!("help board list did not answer");
        };
        assert!(
            one["commands"][0]["does"].is_string(),
            "one command comes whole"
        );
        assert_eq!(names(&["help", "board"]).len(), 7);
        assert_eq!(names(&["help", "--help"]).len(), COMMANDS.len());
        // Input in the person's place is for tests, which send it with this crate's client: no command sends it.
        let help = run(&args(&["help"]), &Env::default());
        let help = help.line().unwrap();
        assert!(
            !help.contains("stand_in") && !help.contains("stand-in"),
            "{help}"
        );

        let output = run(&args(&["help", "draw"]), &Env::default());
        let failure = failure(&output);
        assert_eq!(failure.code, Code::UnknownCommand);
        assert!(failure.message.contains("`draw`"), "{}", failure.message);
    }

    #[test]
    fn a_word_that_is_not_utf8_is_refused_with_one_json_object() {
        use std::os::unix::ffi::OsStringExt as _;

        let line = ["board", "new", "plan", "--title"]
            .map(OsString::from)
            .into_iter()
            .chain([OsString::from_vec(b"a\xff".to_vec())]);

        let output = run_os(line, &Env::default());

        let failure = failure(&output);
        assert_eq!(failure.code, Code::BadArguments);
        assert!(
            failure
                .message
                .starts_with("word 5 of the command line is not UTF-8"),
            "{}",
            failure.message
        );
        let printed: Value = serde_json::from_str(&output.line().unwrap()).unwrap();
        assert_eq!(printed["ok"], false);
    }

    #[test]
    fn board_show_full_and_no_full_ask_for_the_full_view_and_neither_leaves_it_as_it_is() {
        let dir = TestDir::new("board-show-full");
        let socket = dir.join("c.sock");
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        // A call that gives `full` asks the canvas whether it has the full view first.
        let own = described(&describe::description());
        let canvas = canvas_by_command(&socket, 5, move |call| {
            if call["request"]["command"] == "describe" {
                return own.clone();
            }
            let full = call["request"]["full"].as_bool().unwrap_or(false);
            json!({"ok": true, "result": {"board": "talk", "full": full}}).to_string()
        });
        let answers: Vec<Value> = [&["--full"][..], &["--no-full"][..], &[][..]]
            .iter()
            .map(|flags| {
                let line: Vec<&str> = ["board", "show", "talk"]
                    .iter()
                    .chain(flags.iter())
                    .copied()
                    .collect();
                let output = run(&args(&line), &env);
                assert!(output.is_ok(), "{line:?}: {:?}", output.answer());
                serde_json::from_str::<Value>(&output.line().unwrap()).unwrap()["result"].clone()
            })
            .collect();
        let calls = canvas.join().unwrap();
        let sent: Vec<&Value> = calls.iter().map(|call| &call["request"]).collect();
        assert_eq!(
            sent,
            [
                &json!({"command": "describe"}),
                &json!({"command": "board_show", "board": "talk", "full": true}),
                &json!({"command": "describe"}),
                &json!({"command": "board_show", "board": "talk", "full": false}),
                &json!({"command": "board_show", "board": "talk"}),
            ]
        );
        assert_eq!(answers[0], json!({"board": "talk", "full": true}));

        let both = run(
            &args(&["board", "show", "talk", "--full", "--no-full"]),
            &env,
        );
        let failure = failure(&both);
        assert_eq!(failure.code, Code::BadArguments);
        assert!(
            failure.message.contains("give one of them"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn board_show_full_and_slides_say_that_a_canvas_without_the_full_view_is_too_old_and_send_nothing()
     {
        let dir = TestDir::new("full-older");
        let socket = dir.join("c.sock");
        let deck = dir.join("deck.md");
        fs::write(&deck, "# One\n\n---\n\n# Two\n").unwrap();
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        // A canvas from before the full view: its limits lack `page_points`.
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.limits.remove("page_points");
        let before = described(&before);
        let canvas = canvas_by_command(&socket, 3, move |call| {
            assert_eq!(
                call["request"]["command"], "describe",
                "nothing else is sent"
            );
            before.clone()
        });

        let shown = run(&args(&["board", "show", "talk", "--full"]), &env);
        let left = run(&args(&["board", "show", "talk", "--no-full"]), &env);
        let slides = run(
            &args(&["slides", "talk", "--file", deck.to_str().unwrap()]),
            &env,
        );

        let calls = canvas.join().unwrap();
        assert_eq!(calls.len(), 3);
        for (output, lacks) in [
            (&shown, "the field `full` of `board_show`"),
            (&left, "the field `full` of `board_show`"),
            (&slides, "a `pages` node's `size` (the full view)"),
        ] {
            let failure = failure(output);
            assert_eq!(failure.code, Code::OlderCanvas, "{failure:?}");
            assert!(
                failure.message.contains("build 0.0.9")
                    && failure.message.contains(lacks)
                    && failure.message.ends_with("nothing was sent"),
                "{}",
                failure.message
            );
            assert!(failure.hint.contains("canvas restart"), "{failure:?}");
        }
    }

    #[test]
    fn a_board_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("board-refused");
        let env = Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None);
        for (line, code, says) in [
            (
                &["board", "new", "plan"][..],
                Code::BadArguments,
                "needs --title",
            ),
            (
                &["board", "get", "plan", "--revision", "x"][..],
                Code::BadArguments,
                "not `x`",
            ),
            (
                &["board", "get", "plan", "--revision", "+3"][..],
                Code::BadArguments,
                "not `+3`",
            ),
            (
                &["board", "get", "plan", "--out", "plan.json"][..],
                Code::BadArguments,
                "give --document with it",
            ),
            (
                &[
                    "board",
                    "get",
                    "plan",
                    "--document",
                    "--out",
                    "/no/such/dir/plan.json",
                ][..],
                Code::Io,
                "cannot write the document",
            ),
            (
                &["board", "list", "--all", "--session", "a/b"][..],
                Code::BadId,
                "the session `a/b`",
            ),
            (
                &["board", "show", "fig.png"][..],
                Code::BadId,
                "the board `fig.png`",
            ),
            (
                &["board", "show", "plan", "--session", "a/b"][..],
                Code::BadId,
                "the session `a/b`",
            ),
            (
                &["board", "remove"][..],
                Code::BadArguments,
                "needs <board>",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn item_put_sends_the_content_it_read_and_prints_the_answer_as_it_came() {
        let dir = TestDir::new("item-put");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": true, "result": {"board": "plan", "item": "intro", "revision": 2, "replaced": false}}"#;
        let canvas = stand_in(&socket, line);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        )
        .with_input(&b"# Two ways"[..]);

        let output = run(
            &args(&[
                "item",
                "put",
                "plan",
                "intro",
                "--kind",
                "markdown",
                "--stdin",
                "--title",
                "Two ways to go",
            ]),
            &env,
        );

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(
            sent,
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "item_put", "board": "plan",
                "item": {"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "markdown": "# Two ways"}}}})
        );
        assert_eq!(output.line().unwrap(), line);
    }

    /// A WAV written by hand: its RIFF header, then 800 frames of silence, 16-bit PCM in one channel at 8,000 Hz.
    fn tenth_of_a_second_wav() -> Vec<u8> {
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(36u32 + 1600).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16u32.to_le_bytes());
        file.extend_from_slice(&[1, 0, 1, 0]);
        file.extend_from_slice(&8000u32.to_le_bytes());
        file.extend_from_slice(&16_000u32.to_le_bytes());
        file.extend_from_slice(&[2, 0, 16, 0]);
        file.extend_from_slice(b"data");
        file.extend_from_slice(&1600u32.to_le_bytes());
        file.resize(file.len() + 1600, 0);
        file
    }

    #[test]
    fn item_put_of_a_sound_keeps_its_file_in_the_store_first_and_names_it_by_its_hash() {
        let dir = TestDir::new("item-put-sound");
        let socket = dir.join("c.sock");
        let wav = dir.join("tick.wav");
        let bytes = tenth_of_a_second_wav();
        fs::write(&wav, &bytes).unwrap();
        let hash = ContentHash::of(&bytes).to_string();
        let kept = format!(r#"{{"ok": true, "result": {{"hash": "{hash}", "size": 1644}}}}"#);
        let line = r#"{"ok": true, "result": {"board": "plan", "item": "tick", "revision": 2, "replaced": false}}"#;
        let canvas = crate::known::tests::canvas_by_command(&socket, 2, move |call| {
            if call["request"]["command"] == "content_put" {
                kept.clone()
            } else {
                line.to_owned()
            }
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "item",
                "put",
                "plan",
                "tick",
                "--kind",
                "sound",
                "--file",
                wav.to_str().unwrap(),
                "--title",
                "Tick",
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        assert_eq!(calls[0]["request"]["command"], "content_put");
        assert_eq!(calls[0].get("session"), None, "the store is no session's");
        assert_eq!(
            calls[1]["request"],
            json!({"command": "item_put", "board": "plan",
                "item": {"id": "tick", "title": "Tick", "content": {"kind": "sound", "hash": hash}}})
        );
        assert_eq!(output.line().unwrap(), line);

        // A file whose header does not read as a sound's is refused before any call: no canvas listens now.
        fs::write(&wav, b"RIFF\0\0\0\0WAVEjunk").unwrap();
        let refused = run(
            &args(&[
                "item",
                "put",
                "plan",
                "tick",
                "--kind",
                "sound",
                "--file",
                wav.to_str().unwrap(),
            ]),
            &env,
        );
        let Answer::Failed(failure) = refused.answer() else {
            panic!("{:?}", refused.answer());
        };
        assert_eq!(failure.code, Code::BadContent, "{failure:?}");
    }

    /// A file of `size` bytes that the command line takes for a PNG: its signature, which is all it looks at, then
    /// zeros. The canvas decodes it.
    fn png_of(size: usize) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(size, 0);
        bytes
    }

    /// A stand-in canvas on `socket` that answers `connections` calls of `content_part` as a canvas would that takes
    /// each part at the offset it names, and hands back the calls it read.
    fn taking_parts(
        socket: &std::path::Path,
        connections: usize,
        then: &'static str,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        canvas_by_command(socket, connections, move |call| {
            let request = &call["request"];
            if request["command"] != "content_part" {
                return then.to_owned();
            }
            let part: Bytes = serde_json::from_value(request["bytes"].clone()).unwrap();
            let received = request["offset"].as_u64().unwrap() + part.0.len() as u64;
            json!({"ok": true, "result": {"hash": request["hash"], "size": request["size"], "received": received}})
                .to_string()
        })
    }

    #[test]
    fn content_put_of_a_file_past_one_calls_cap_sends_it_in_parts_and_prints_the_wholes_answer() {
        let dir = TestDir::new("content-put-parts");
        let socket = dir.join("c.sock");
        let file = dir.join("wide.png");
        let bytes = png_of(20 * 1024 * 1024);
        fs::write(&file, &bytes).unwrap();
        let (hash, size) = (ContentHash::of(&bytes), bytes.len() as u64);
        let canvas = taking_parts(&socket, 2, "");
        let env = Env::new([("CANVAS_SOCKET", socket.clone().into_os_string())], None);

        let output = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "image",
                "--file",
                file.to_str().unwrap(),
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        let parts: Vec<(u64, usize)> = calls
            .iter()
            .map(|call| {
                let request = &call["request"];
                assert_eq!(request["command"], "content_part");
                assert_eq!(
                    (&request["hash"], &request["size"]),
                    (&json!(hash), &json!(size))
                );
                assert_eq!(call.get("session"), None, "the store is no session's");
                let part: Bytes = serde_json::from_value(request["bytes"].clone()).unwrap();
                (request["offset"].as_u64().unwrap(), part.0.len())
            })
            .collect();
        assert_eq!(
            parts,
            [
                (0, MAX_CONTENT_BYTES),
                (MAX_CONTENT_BYTES as u64, 4 * 1024 * 1024)
            ]
        );
        assert_eq!(
            output.answer(),
            &Answer::done(ContentKept {
                hash: hash.clone(),
                size
            })
        );

        // A canvas whose `received` does not move forward twice in a row ends the put with a failure, not a loop: a
        // bug in the canvas, not a disk that failed.
        let stuck = dir.join("d.sock");
        let answer =
            json!({"ok": true, "result": {"hash": hash, "size": size, "received": 0}}).to_string();
        let canvas = canvas_by_command(&stuck, 2, move |_| answer.clone());
        let env = Env::new([("CANVAS_SOCKET", stuck.clone().into_os_string())], None);
        let output = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "image",
                "--file",
                file.to_str().unwrap(),
            ]),
            &env,
        );
        assert_eq!(canvas.join().unwrap().len(), 2);
        assert_eq!(
            failure(&output).code,
            Code::Internal,
            "{:?}",
            output.answer()
        );
        assert_eq!(
            failure(&output).hint,
            "this is a bug in the canvas: report it with the command"
        );
        assert!(
            failure(&output).message.contains("took no part"),
            "{:?}",
            output.answer()
        );
    }

    #[test]
    fn item_put_of_an_image_past_one_calls_cap_keeps_it_in_the_store_in_parts_and_names_it_by_its_hash()
     {
        let dir = TestDir::new("item-put-parts");
        let socket = dir.join("c.sock");
        let file = dir.join("wide.png");
        let bytes = png_of(20 * 1024 * 1024);
        fs::write(&file, &bytes).unwrap();
        let hash = ContentHash::of(&bytes).to_string();
        let line = r#"{"ok": true, "result": {"board": "plan", "item": "view", "revision": 2, "replaced": false}}"#;
        let canvas = taking_parts(&socket, 3, line);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "item",
                "put",
                "plan",
                "view",
                "--kind",
                "image",
                "--file",
                file.to_str().unwrap(),
                "--alt",
                "a wide view",
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        let commands: Vec<&Value> = calls
            .iter()
            .map(|call| &call["request"]["command"])
            .collect();
        assert_eq!(commands, ["content_part", "content_part", "item_put"]);
        assert_eq!(
            calls[2]["request"]["item"]["content"],
            json!({"kind": "image", "hash": hash, "alt": "a wide view"})
        );
        assert_eq!(output.line().unwrap(), line);
    }

    #[test]
    fn a_text_past_one_contents_cap_is_refused_before_any_call_and_an_image_as_long_is_not() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("text-past-cap");
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("c.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let file = dir.join("long.txt");
        fs::write(&file, vec![b'x'; 20 * 1024 * 1024]).unwrap();
        let path = file.to_str().unwrap();

        for line in [
            &[
                "item", "put", "plan", "notes", "--kind", "text", "--file", path,
            ][..],
            &["content", "put", "--kind", "text", "--file", path],
            &["content", "put", "--kind", "table", "--file", path],
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::TooLarge, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(&format!(
                    "holds more than the {MAX_CONTENT_BYTES} bytes a content of its kind may hold"
                )),
                "{failure:?}"
            );
        }
        // An image as long is read, and goes to the canvas, which is not there.
        fs::write(&file, png_of(20 * 1024 * 1024)).unwrap();
        let output = run(
            &args(&["content", "put", "--kind", "image", "--file", path]),
            &env,
        );
        assert_eq!(failure(&output).code, Code::NotRunning);
    }

    #[test]
    fn a_put_in_parts_to_a_canvas_from_before_them_says_the_canvas_is_older_and_how_to_get_a_newer_one()
     {
        let dir = TestDir::new("parts-older");
        let socket = dir.join("c.sock");
        let file = dir.join("wide.png");
        fs::write(&file, png_of(20 * 1024 * 1024)).unwrap();
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.requests.retain(|command| command != "content_part");
        let description = described(&before);
        // A canvas from before reads a long call only for a request it knows to carry content.
        let refusal = json!({"ok": false, "error": {"code": "too_large",
            "message": "the request holds 22369798 bytes, past the cap of 1048576 for a request that carries no content",
            "hint": "send less at once"}})
        .to_string();
        let canvas = canvas_by_command(&socket, 2, move |call| {
            if call["request"]["command"] == "describe" {
                description.clone()
            } else {
                refusal.clone()
            }
        });
        let env = Env::new([("CANVAS_SOCKET", socket.clone().into_os_string())], None);

        let output = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "image",
                "--file",
                file.to_str().unwrap(),
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        assert_eq!(calls[0]["request"]["command"], "content_part");
        let failure = failure(&output);
        assert_eq!(failure.code, Code::OlderCanvas, "{failure:?}");
        assert!(
            failure
                .message
                .contains("build 0.0.9, lacks what this call uses: the request `content_part`"),
            "{failure:?}"
        );
        assert!(
            failure.hint.contains("`canvas restart`"),
            "{}",
            failure.hint
        );
    }

    #[test]
    fn an_item_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("item-refused");
        let env = Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None);
        let long = "w".repeat(symbios_canvas_protocol::MAX_LABEL_BYTES + 1);
        for (line, code, says) in [
            (
                &[
                    "item",
                    "put",
                    "plan",
                    "intro",
                    "--kind",
                    "text",
                    "--stdin",
                    "--caption",
                    long.as_str(),
                ][..],
                Code::TooLarge,
                "the caption holds",
            ),
            (
                &["board", "new", "plan", "--title", long.as_str()][..],
                Code::TooLarge,
                "the title holds",
            ),
            (
                &["item", "put", "plan", "intro", "--stdin"][..],
                Code::BadArguments,
                "needs --kind",
            ),
            (
                &["item", "put", "plan", "intro", "--kind", "text"][..],
                Code::BadArguments,
                "needs its content",
            ),
            (
                &[
                    "item", "put", "plan", "intro", "--kind", "text", "--stdin", "--file", "x",
                ][..],
                Code::BadArguments,
                "was given more",
            ),
            (
                &[
                    "item",
                    "put",
                    "plan",
                    "intro",
                    "--kind",
                    "text",
                    "--stdin",
                    "--hash",
                    "4a7d1ed414474e40c3b2a19f0e5d6c7b",
                ][..],
                Code::BadArguments,
                "one of --file, --stdin and --hash",
            ),
            (
                &[
                    "item", "put", "plan", "intro", "--kind", "text", "--hash", "5e1f",
                ][..],
                Code::BadArguments,
                "`5e1f` is not a hash",
            ),
            (
                &[
                    "item",
                    "put",
                    "plan",
                    "intro",
                    "--kind",
                    "text",
                    "--alt",
                    "a",
                    "--hash",
                    "4a7d1ed414474e40c3b2a19f0e5d6c7b",
                ][..],
                Code::BadArguments,
                "`--alt` is for an image",
            ),
            (
                &["content", "put", "--stdin"][..],
                Code::BadArguments,
                "`content put` needs --kind",
            ),
            (
                &["content", "put", "--kind", "text"][..],
                Code::BadArguments,
                "needs its content: --file <path>, or --stdin",
            ),
            (
                &["content", "put", "--kind", "image", "--stdin"][..],
                Code::BadContent,
                "neither a PNG nor a JPEG",
            ),
            (
                &["content", "has"][..],
                Code::BadArguments,
                "needs <hash>...",
            ),
            (
                &["content", "has", "4a7d1ed414474e40c3b2a19f0e5d6c7b", "../x"][..],
                Code::BadArguments,
                "`../x` is not a hash",
            ),
            (
                &["item", "put", "plan", "intro", "--kind", "chart", "--stdin"][..],
                Code::BadArguments,
                "no kind `chart`",
            ),
            (
                &["item", "put", "plan", "intro", "--kind", "image", "--stdin"][..],
                Code::BadContent,
                "neither a PNG nor a JPEG",
            ),
            (
                &[
                    "item", "put", "plan", "fig.png", "--kind", "text", "--stdin",
                ][..],
                Code::BadId,
                "the item `fig.png`",
            ),
            (
                &["item", "remove", "plan"][..],
                Code::BadArguments,
                "needs <item>",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {}", failure.message);
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    /// A command line's words as a shell splits it: at spaces, outside double quotes.
    fn shell_words(line: &str) -> Vec<String> {
        let (mut words, mut word, mut quoted, mut begun) =
            (Vec::new(), String::new(), false, false);
        for character in line.chars() {
            match character {
                '"' => (quoted, begun) = (!quoted, true),
                ' ' if !quoted => {
                    if begun {
                        words.push(std::mem::take(&mut word));
                        begun = false;
                    }
                }
                _ => {
                    word.push(character);
                    begun = true;
                }
            }
        }
        assert!(!quoted, "a quote left open in `{line}`");
        if begun {
            words.push(word);
        }
        words
    }

    #[test]
    fn every_commands_example_reads_as_that_command_through_its_own_words() {
        assert_eq!(
            shell_words(r#"canvas board new plan --title "The plan""#),
            ["canvas", "board", "new", "plan", "--title", "The plan"]
        );
        for command in &COMMANDS {
            let words = shell_words(command.example);
            assert_eq!(words[0], "canvas", "{}", command.example);
            if command.runs == Runs::Help {
                // `canvas help` reads its words before any command does, and runs nothing but itself.
                assert!(
                    run(&words[1..], &Env::default()).is_ok(),
                    "{}",
                    command.example
                );
                continue;
            }
            let (found, rest) = find(&words[1..])
                .unwrap_or_else(|failure| panic!("{}: {failure:?}", command.example));
            assert_eq!(found.takes.name, command.takes.name, "{}", command.example);
            let read = Words::read(&found.takes, rest)
                .unwrap_or_else(|failure| panic!("{}: {failure:?}", command.example));
            assert!(!read.asks_help(), "{}", command.example);
        }

        let output = run(&args(&["help", "item", "put"]), &Env::default());
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(
            result["commands"][0]["example"],
            "canvas item put plan intro --kind markdown --file intro.md --title \"Where we are\""
        );
    }

    #[test]
    fn kinds_prints_every_kind_from_the_protocol_crate_with_how_the_command_line_reads_it_without_a_canvas()
     {
        let output = run(&args(&["kinds", "--all"]), &Env::default());

        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(result["described_by"], "command line");
        assert!(
            result["note"]
                .as_str()
                .is_some_and(|note| note.contains("XDG_RUNTIME_DIR"))
        );
        assert_eq!(result.get("only_command_line_knows"), None);
        assert_eq!(result["build"], describe::BUILD);
        assert_eq!(result["command_line_build"], describe::BUILD);
        assert_eq!(result["protocol"], PROTOCOL_VERSION);
        assert_eq!(result["requests"], json!(describe::answered()));
        assert_eq!(result["layout"], json!(describe::layout_fields()));
        assert_eq!(result["apply"], json!(describe::apply_fields()));
        assert_eq!(result["changes"], json!(describe::change_fields()));
        assert_eq!(result["values"], json!(describe::value_types()));
        assert_eq!(result["event"], json!(describe::event_fields()));
        assert_eq!(result["events"], json!(describe::event_kinds()));
        assert_eq!(result["events"][0]["kind"], "press");
        assert_eq!(result["limits"], json!(describe::limits()));
        assert_eq!(result["tracks"], json!(describe::track_fields()));
        assert_eq!(result["transitions"], json!(describe::transition_fields()));
        assert_eq!(result["targets"], json!(describe::target_fields()));
        assert_eq!(result["eases"], json!(describe::ease_fields()));
        assert_eq!(result["chimes"], json!(describe::chime_fields()));
        let item: Vec<&str> = result["item"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            item,
            [
                "id", "title", "caption", "mark", "marks", "content", "do", "links", "live"
            ]
        );
        assert_eq!(result["operators"], json!(describe::operator_fields()));
        assert_eq!(result["actions"], json!(describe::action_fields()));
        assert_eq!(result["triggers"], json!(describe::trigger_fields()));
        assert_eq!(
            result["key_names"],
            json!(bindable_key_names().collect::<Vec<_>>())
        );
        let kinds = result["kinds"].as_array().unwrap();
        let names: Vec<&str> = kinds
            .iter()
            .map(|kind| kind["kind"].as_str().unwrap())
            .collect();
        assert_eq!(names, Content::KINDS);
        for (kind, info) in kinds.iter().zip(describe::kinds()) {
            assert_eq!(kind["shows"], info.shows.as_str());
            assert_eq!(kind["since"], info.since.as_str());
            assert_eq!(kind["fields"], json!(info.fields));
            assert_eq!(kind["limits"], json!(info.limits));
            // The live properties every kind has are said once, under `live`, and each kind's own in its own.
            let every = result["live"].as_array().unwrap();
            let own = kind["live"].as_array().unwrap();
            assert_eq!(every.len() + own.len(), info.live.len(), "{kind}");
            for property in &info.live {
                let property = json!(property);
                assert_ne!(every.contains(&property), own.contains(&property), "{kind}");
            }
            let from = kind["from"].as_str().unwrap_or_default();
            if symbios_canvas_protocol::Control::KINDS.contains(&info.kind.as_str())
                || info.kind == "feed"
            {
                // Only a document or a patch puts a control or a feed: no file holds one, and `canvas item put` puts
                // none.
                assert!(
                    from.contains("canvas board apply") && !from.contains("--hash"),
                    "{kind}"
                );
                assert_eq!(kind.get("options"), None, "{kind}");
            } else if info.kind == "scene" {
                // A scene is read from its JSON, and held as it is put: no hash names one.
                assert!(
                    from.contains("as a file or stdin") && !from.contains("--hash"),
                    "{kind}"
                );
                assert_eq!(kind["options"], json!(["--title", "--caption"]));
            } else {
                assert!(from.contains("--hash"), "{kind}");
                assert_eq!(kind["options"][0], "--title");
            }
        }
        assert_eq!(
            kinds[2]["options"],
            json!(["--title", "--caption", "--alt"])
        );
        let every: Vec<&str> = result["live"]
            .as_array()
            .unwrap()
            .iter()
            .map(|property| property["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            every,
            [
                "shown",
                "title",
                "caption",
                "mark",
                "clip_left",
                "clip_top",
                "clip_right",
                "clip_bottom"
            ]
        );
        let text: Vec<&str> = kinds[0]["live"]
            .as_array()
            .unwrap()
            .iter()
            .map(|property| property["name"].as_str().unwrap())
            .collect();
        assert_eq!(text, ["text"], "a kind's own");
    }

    /// The answer `canvas kinds --all` gives in `env`.
    fn kinds(env: &Env) -> Value {
        match run(&args(&["kinds", "--all"]), env).answer() {
            Answer::Done(result) => result.clone(),
            Answer::Failed(failure) => panic!("{failure:?}"),
        }
    }

    #[test]
    fn kinds_prints_the_running_canvass_description_and_what_only_the_command_line_knows() {
        let dir = TestDir::new("kinds-canvas");
        let socket = dir.join("c.sock");
        let lesser_line = described(&lesser());
        let canvas = canvas_by_command(&socket, 1, move |_| lesser_line.clone());

        let result = kinds(&Env::new([("CANVAS_SOCKET", &socket)], None));

        let calls = canvas.join().unwrap();
        assert_eq!(calls[0]["request"], json!({"command": "describe"}));
        assert_eq!(result["described_by"], "canvas");
        assert_eq!(result["build"], "0.0.9");
        assert_eq!(result["command_line_build"], describe::BUILD);
        assert_eq!(result.get("note"), None);
        let names: Vec<&str> = result["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|kind| kind["kind"].as_str().unwrap())
            .collect();
        let mut lesser_kinds = vec![
            "text", "markdown", "image", "styled", "code", "draw", "sound", "scene", "feed",
        ];
        lesser_kinds.extend(symbios_canvas_protocol::Control::KINDS);
        assert_eq!(names, lesser_kinds);
        // The command line's own reading of a kind is joined to the canvas's description of it.
        assert_eq!(
            result["kinds"][2]["options"],
            json!(["--title", "--caption", "--alt"])
        );
        let image_fields: Vec<&str> = result["kinds"][2]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert_eq!(image_fields, ["image", "hash"], "as the canvas has them");
        assert_eq!(
            result["only_command_line_knows"],
            json!([
                "the request `board_show`",
                "the field `alt` of the kind `image`",
                "the kind `table`",
                "the layout's key `weight`"
            ])
        );
    }

    #[test]
    fn kinds_says_why_the_command_line_describes_itself() {
        let dir = TestDir::new("kinds-none");
        let none = kinds(&Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None));
        assert_eq!(none["described_by"], "command line");
        assert!(
            none["note"].as_str().unwrap().contains("canvas start"),
            "{none}"
        );

        let socket = dir.join("old.sock");
        let canvas = stand_in(
            &socket,
            r#"{"ok": false, "error": {"code": "bad_request", "message": "the canvas could not read the request: unknown variant `describe`", "hint": "h"}}"#,
        );
        let older = kinds(&Env::new([("CANVAS_SOCKET", &socket)], None));
        canvas.join().unwrap();
        assert_eq!(older["described_by"], "command line");
        let note = older["note"].as_str().unwrap();
        assert!(
            note.contains("before it")
                && note.contains("canvas restart")
                && note.contains("person's call"),
            "{note}"
        );
        assert_eq!(
            older["kinds"].as_array().unwrap().len(),
            Content::KINDS.len()
        );
    }

    #[test]
    fn a_kind_the_running_canvas_lacks_is_refused_with_the_fix_and_every_other_command_still_works()
    {
        let dir = TestDir::new("lesser");
        let socket = dir.join("c.sock");
        let lesser_line = described(&lesser());
        let fault = r#"{"ok": false, "error": {"code": "internal", "message": "a fault of its own", "hint": "h"}}"#;
        // A canvas that knows less than this command line: it refuses a table as a call it cannot read, as such a
        // canvas does, and answers every other call.
        let canvas = canvas_by_command(&socket, 8, move |call| {
            let request = &call["request"];
            match request["command"].as_str().unwrap_or_default() {
                "describe" => lesser_line.clone(),
                "item_put" if request["item"]["content"]["kind"] == "table" => {
                    r#"{"ok": false, "error": {"code": "bad_request", "message": "the canvas could not read the request: unknown variant `table`, expected one of `text`, `markdown`, `image`", "hint": "h"}}"#
                        .to_owned()
                }
                "item_put" => r#"{"ok": true, "result": {"board": "plan", "item": "intro", "revision": 2, "replaced": false}}"#.to_owned(),
                "board_list" => r#"{"ok": true, "result": {"boards": []}}"#.to_owned(),
                "board_new" => fault.to_owned(),
                "status" => r#"{"ok": true, "result": {"app": "0.0.9", "protocol": 1, "pid": 7}}"#.to_owned(),
                other => panic!("the stand-in was not asked `{other}`"),
            }
        });
        let env = |input: &'static [u8]| {
            Env::new(
                [
                    ("CANVAS_SOCKET", socket.clone().into_os_string()),
                    ("CANVAS_SESSION", "s1".into()),
                ],
                None,
            )
            .with_input(input)
        };

        let table = run(
            &args(&["item", "put", "plan", "times", "--kind", "table", "--stdin"]),
            &env(b"build,seconds\n0.26.2,41\n"),
        );
        let text = run(
            &args(&["item", "put", "plan", "intro", "--kind", "text", "--stdin"]),
            &env(b"Where we are"),
        );
        let listed = run(&args(&["board", "list"]), &env(b""));
        let refused = run(
            &args(&["board", "new", "plan", "--title", "The plan"]),
            &env(b""),
        );
        let status = run(&args(&["status"]), &env(b""));
        let described = kinds(&env(b""));

        let calls = canvas.join().unwrap();
        let older = failure(&table);
        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older.message.contains("build 0.0.9") && older.message.contains("the kind `table`"),
            "{}",
            older.message
        );
        assert!(older.hint.contains("`canvas restart`"), "{}", older.hint);
        assert!(text.is_ok() && listed.is_ok() && status.is_ok());
        // A refusal of a call that uses nothing the canvas lacks is printed as it came.
        assert_eq!(refused.line().unwrap(), fault);
        assert_eq!(described["described_by"], "canvas");
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "item_put",
                "describe",
                "item_put",
                "board_list",
                "board_new",
                "describe",
                "status",
                "describe"
            ]
        );
    }

    #[test]
    fn an_unknown_command_fails_with_a_code_and_a_hint() {
        let output = run(&args(&["draw", "now"]), &Env::default());
        let failure = failure(&output);
        assert_eq!(failure.code, Code::UnknownCommand);
        assert!(failure.message.contains("`draw`"), "{}", failure.message);
        assert!(failure.hint.contains("canvas help"), "{}", failure.hint);
        assert!(!output.is_ok());
    }

    #[test]
    fn a_command_given_an_argument_it_does_not_take_says_how_to_run_it() {
        let output = run(&args(&["status", "--all"]), &Env::default());
        let failure = failure(&output);
        assert_eq!(failure.code, Code::BadArguments);
        assert!(failure.hint.contains("`canvas status`"), "{}", failure.hint);
    }

    #[test]
    fn status_prints_the_canvas_line_as_it_came() {
        let dir = TestDir::new("status");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": true, "result": {"app": "0.1.0", "protocol": 1, "pid": 7, "colour": "teal"}}"#;
        let canvas = stand_in(&socket, line);
        let env = Env::new([("CANVAS_SOCKET", &socket)], None);

        let output = run(&args(&["status"]), &env);

        canvas.join().unwrap();
        assert!(output.is_ok());
        assert_eq!(output.line().unwrap(), line);
    }

    #[test]
    fn restart_prints_a_canvas_failure_as_it_came() {
        let dir = TestDir::new("restart-refused");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": false, "error": {"code": "queue_full", "message": "m", "hint": "h", "retry": 3}}"#;
        let canvas = stand_in(&socket, line);
        let app = dir.join("app");
        std::fs::write(&app, b"").unwrap();
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone()),
                ("CANVAS_APP", app),
                ("XDG_STATE_HOME", dir.join("state")),
            ],
            None,
        );

        let output = run(&args(&["restart"]), &env);

        assert!(canvas.join().unwrap().contains("\"stop\""));
        assert!(!output.is_ok());
        assert_eq!(output.line().unwrap(), line);
    }

    #[test]
    fn status_refuses_a_canvas_of_another_protocol() {
        let dir = TestDir::new("status-v2");
        let socket = dir.join("c.sock");
        let canvas = stand_in(
            &socket,
            r#"{"ok": true, "result": {"app": "0.9.0", "protocol": 2}}"#,
        );
        let env = Env::new([("CANVAS_SOCKET", &socket)], None);

        let output = run(&args(&["status"]), &env);

        canvas.join().unwrap();
        assert_eq!(failure(&output).code, Code::ProtocolMismatch);
    }

    #[test]
    fn layout_set_sends_the_layout_it_reads_and_default_sends_none() {
        let dir = TestDir::new("layout-set");
        let line = r#"{"ok": true, "result": {"board": "plan", "revision": 4}}"#;
        let env = |socket: &std::path::Path| {
            Env::new(
                [
                    ("CANVAS_SOCKET", socket.as_os_str().to_owned()),
                    ("CANVAS_SESSION", "s1".into()),
                ],
                None,
            )
            .with_input(
                "\u{feff}{\"row\": [{\"item\": \"before\", \"weight\": 2}, {\"item\": \"after\"}]}"
                    .as_bytes(),
            )
        };
        let (read, default) = (dir.join("read.sock"), dir.join("default.sock"));

        let canvas = stand_in(&read, line);
        let output = run(&args(&["layout", "set", "plan", "--stdin"]), &env(&read));
        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        let canvas = stand_in(&default, line);
        let back = run(
            &args(&["layout", "set", "plan", "--default"]),
            &env(&default),
        );
        let sent_back: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();

        assert_eq!(output.line().unwrap(), line);
        assert_eq!(sent["session"], "s1");
        assert_eq!(
            sent["request"],
            json!({"command": "layout_set", "board": "plan", "layout": {"row": [{"item": "before", "weight": 2.0}, {"item": "after"}]}})
        );
        assert!(back.is_ok());
        assert_eq!(
            sent_back["request"],
            json!({"command": "layout_set", "board": "plan", "layout": null})
        );
    }

    #[test]
    fn layout_set_refuses_no_layout_two_of_them_and_one_that_does_not_read_before_any_call() {
        let dir = TestDir::new("layout-refused");
        // No canvas answers there: a call would fail as `not_running`.
        let env = Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None);
        let unknown_key = dir.join("grid.json");
        std::fs::write(&unknown_key, b"{\"grid\": []}").unwrap();
        let empty_row = dir.join("empty.json");
        std::fs::write(
            &empty_row,
            b"{\"column\": [{\"item\": \"a\"}, {\"row\": []}]}",
        )
        .unwrap();
        let missing = dir.join("missing.json");
        let path = |path: &std::path::Path| path.to_str().unwrap().to_owned();

        for (line, code) in [
            (vec!["layout", "set", "plan"], Code::BadArguments),
            (
                vec!["layout", "set", "plan", "--stdin", "--default"],
                Code::BadArguments,
            ),
            (
                vec!["layout", "set", "plan", "--file", &path(&unknown_key)],
                Code::BadLayout,
            ),
            (
                vec!["layout", "set", "plan", "--file", &path(&empty_row)],
                Code::BadLayout,
            ),
            (
                vec!["layout", "set", "plan", "--file", &path(&missing)],
                Code::Io,
            ),
        ] {
            let output = run(&args(&line), &env);
            assert_eq!(failure(&output).code, code, "{line:?}");
        }
    }

    #[test]
    fn every_command_but_start_and_restart_says_when_no_canvas_runs() {
        let dir = TestDir::new("none");
        let env = Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None);
        for command in ["status", "stop"] {
            let output = run(&args(&[command]), &env);
            assert_eq!(failure(&output).code, Code::NotRunning, "{command}");
        }
    }

    #[test]
    fn show_asks_for_the_board_in_the_same_call_as_its_change() {
        let dir = TestDir::new("board-show-flag");
        let socket = dir.join("c.sock");
        let document = dir.join("board.json");
        std::fs::write(&document, r#"{"title": "Review"}"#).unwrap();
        let patch = dir.join("patch.json");
        std::fs::write(&patch, r#"[{"title": "Review again"}]"#).unwrap();
        let canvas = canvas_by_command(&socket, 4, |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "board_apply" => {
                    json!({"board": "review", "revision": 1, "created": true, "changed": true})
                }
                "board_patch" => json!({"board": "review", "revision": 2, "changed": true}),
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let (document, patch) = (document.to_str().unwrap(), patch.to_str().unwrap());

        for words in [
            &["board", "apply", "review", "--file", document, "--show"][..],
            &["board", "apply", "review", "--file", document],
            &["board", "patch", "review", "--show", "--file", patch],
            &["board", "patch", "review", "--file", patch],
        ] {
            assert!(run(&args(words), &env).is_ok(), "{words:?}");
        }

        let calls = canvas.join().unwrap();
        let shown: Vec<(&str, Option<bool>)> = calls
            .iter()
            .map(|call| {
                (
                    call["request"]["command"].as_str().unwrap(),
                    call["request"]["show"].as_bool(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("board_apply", Some(true)),
                ("board_apply", None),
                ("board_patch", Some(true)),
                ("board_patch", None),
            ]
        );
    }

    /// A canvas's answer to `snapshot`: a picture of 64x32 whose PNG is `png`, of revision 7, drawn at
    /// 1765400000.125 s.
    fn taken(png: &[u8]) -> String {
        serde_json::to_string(&Answer::done(SnapshotTaken {
            png: Bytes(png.to_vec()),
            width: 64,
            height: 32,
            revision: 7,
            drawn_at: Some(1_765_400_000_125_000),
            moments: None,
            frames: Vec::new(),
            items: None,
        }))
        .unwrap()
    }

    #[test]
    fn snapshot_after_a_change_is_a_call_of_its_own_whose_picture_the_answer_adds_and_a_refused_change_takes_none()
     {
        let dir = TestDir::new("board-snapshot-flag");
        let socket = dir.join("c.sock");
        let document = dir.join("board.json");
        std::fs::write(&document, r#"{"title": "Review"}"#).unwrap();
        let patch = dir.join("patch.json");
        std::fs::write(&patch, r#"[{"title": "Review again"}]"#).unwrap();
        let png = b"\x89PNG not really".to_vec();
        let canvas_png = png.clone();
        let canvas = canvas_by_command(&socket, 7, move |call| {
            let board = call["request"]["board"].as_str().unwrap();
            match (call["request"]["command"].as_str().unwrap(), board) {
                ("board_apply", "refused") => serde_json::to_string(&Answer::Failed(Failure::new(
                    Code::BadDocument,
                    "the document has 1 problem",
                    "fix each problem at its place",
                )))
                .unwrap(),
                ("board_apply", _) => json!({"ok": true, "result": {"board": board, "revision": 1, "created": true, "changed": true}}).to_string(),
                ("board_patch", _) => json!({"ok": true, "result": {"board": board, "revision": 2, "changed": true}}).to_string(),
                ("snapshot", "large") => serde_json::to_string(&Answer::Failed(Failure::new(
                    Code::TooLarge,
                    "the snapshot's PNG is 17000000 bytes, past the 16777216 an answer carries",
                    "ask for a smaller size",
                )))
                .unwrap(),
                ("snapshot", _) => taken(&canvas_png),
                (other, _) => panic!("the command line sent `{other}`"),
            }
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let (document, patch) = (document.to_str().unwrap(), patch.to_str().unwrap());
        let picture = |name: &str| dir.join(name).to_str().unwrap().to_owned();
        let (applied, patched, refused, large) = (
            picture("applied.png"),
            picture("patched.png"),
            picture("refused.png"),
            picture("large.png"),
        );

        let apply = run(
            &args(&[
                "board",
                "apply",
                "review",
                "--file",
                document,
                "--snapshot",
                &applied,
            ]),
            &env,
        );
        let patch = run(
            &args(&[
                "board",
                "patch",
                "review",
                "--file",
                patch,
                "--snapshot",
                &patched,
                "--show",
            ]),
            &env,
        );
        let refusal = run(
            &args(&[
                "board",
                "apply",
                "refused",
                "--file",
                document,
                "--snapshot",
                &refused,
            ]),
            &env,
        );
        let too_large = run(
            &args(&[
                "board",
                "apply",
                "large",
                "--file",
                document,
                "--snapshot",
                &large,
            ]),
            &env,
        );

        let result = |output: &Output| match output.answer() {
            Answer::Done(result) => result.clone(),
            Answer::Failed(failure) => panic!("failed: {failure:?}"),
        };
        assert_eq!(result(&apply)["revision"], 1);
        assert_eq!(
            result(&apply)["snapshot"],
            json!({"ok": true, "result": {
                "path": applied, "width": 64, "height": 32, "revision": 7, "drawn_at": 1_765_400_000_125_000_u64
            }})
        );
        assert_eq!(std::fs::read(&applied).unwrap(), png);
        assert_eq!(result(&patch)["revision"], 2);
        assert_eq!(
            result(&patch)["snapshot"]["result"]["path"],
            patched.as_str()
        );
        assert_eq!(std::fs::read(&patched).unwrap(), png);
        // A refused change takes no picture, and its refusal is printed as it came.
        assert_eq!(failure(&refusal).code, Code::BadDocument);
        assert!(matches!(refusal, Output::Passed(_)));
        assert!(!Path::new(&refused).exists());
        // A picture the canvas refuses leaves the change standing: the answer says both.
        assert!(too_large.is_ok());
        assert_eq!(result(&too_large)["changed"], true);
        assert_eq!(result(&too_large)["snapshot"]["ok"], false);
        assert_eq!(result(&too_large)["snapshot"]["error"]["code"], "too_large");
        assert!(!Path::new(&large).exists());

        let calls = canvas.join().unwrap();
        let sent: Vec<(&str, &str)> = calls
            .iter()
            .map(|call| {
                (
                    call["request"]["command"].as_str().unwrap(),
                    call["request"]["board"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            sent,
            [
                ("board_apply", "review"),
                ("snapshot", "review"),
                ("board_patch", "review"),
                ("snapshot", "review"),
                ("board_apply", "refused"),
                ("board_apply", "large"),
                ("snapshot", "large"),
            ]
        );
        assert_eq!(
            calls[2]["request"]["show"], true,
            "--show rides with the patch"
        );
        for call in calls
            .iter()
            .filter(|call| call["request"]["command"] == "snapshot")
        {
            assert_eq!(call["session"], "s1");
            assert_eq!(call["request"].as_object().unwrap().len(), 2, "{call}");
        }
    }

    #[test]
    fn a_picture_that_fails_after_the_change_says_why_as_canvas_snapshot_would_and_without_the_option_the_line_is_the_canvass()
     {
        let dir = TestDir::new("board-snapshot-fails");
        let socket = dir.join("c.sock");
        let document = dir.join("board.json");
        std::fs::write(&document, r#"{"title": "Review"}"#).unwrap();
        let patch = dir.join("patch.json");
        std::fs::write(&patch, r#"[{"title": "Review again"}]"#).unwrap();
        // A refusal with a code and a field this build does not know, as a canvas of a later build may give it.
        let busy = r#"{"ok": false, "error": {"code": "busy", "message": "drawing another picture", "hint": "ask again", "retry_ms": 200}}"#;
        // Answers with a key no canvas of this build gives, which a line made again would lose.
        let applied = r#"{"ok": true, "result": {"board": "plain", "revision": 1, "created": true, "changed": true}, "later": 1}"#;
        let patched = r#"{"ok": true, "result": {"board": "plain", "revision": 2, "changed": true}, "later": 2}"#;
        let vanish = dir.join("vanish.png");
        let in_the_way = vanish.clone();
        let canvas = canvas_by_command(&socket, 6, move |call| {
            let board = call["request"]["board"].as_str().unwrap();
            match (call["request"]["command"].as_str().unwrap(), board) {
                ("board_apply", "plain") => applied.to_owned(),
                ("board_patch", "plain") => patched.to_owned(),
                ("board_apply", _) => {
                    if board == "vanish" {
                        // A directory comes where the picture was to go, after the command line checked the path.
                        std::fs::create_dir(&in_the_way).unwrap();
                    }
                    json!({"ok": true, "result": {"board": board, "revision": 1, "created": true, "changed": true}}).to_string()
                }
                ("snapshot", "busy") => busy.to_owned(),
                ("snapshot", _) => taken(b"\x89PNG not really"),
                (other, _) => panic!("the command line sent `{other}`"),
            }
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let (document, patch) = (document.to_str().unwrap(), patch.to_str().unwrap());
        let refused = dir.join("busy.png");

        let busy_apply = run(
            &args(&[
                "board",
                "apply",
                "busy",
                "--file",
                document,
                "--snapshot",
                refused.to_str().unwrap(),
            ]),
            &env,
        );
        let vanish_apply = run(
            &args(&[
                "board",
                "apply",
                "vanish",
                "--file",
                document,
                "--snapshot",
                vanish.to_str().unwrap(),
            ]),
            &env,
        );
        let plain_apply = run(
            &args(&["board", "apply", "plain", "--file", document]),
            &env,
        );
        let plain_patch = run(&args(&["board", "patch", "plain", "--file", patch]), &env);

        // The canvas's refusal of the picture is what `canvas snapshot` prints for it: as it came, its code kept.
        let Answer::Done(made) = busy_apply.answer() else {
            panic!("the change failed: {busy_apply:?}");
        };
        assert_eq!(made["changed"], true, "{made}");
        assert_eq!(
            made["snapshot"],
            serde_json::from_str::<Value>(busy).unwrap()
        );
        assert!(!refused.exists());
        // A picture that came but could not be written says why, and leaves no part of itself beside the place.
        assert!(vanish_apply.is_ok());
        let Answer::Done(made) = vanish_apply.answer() else {
            panic!("the change failed: {vanish_apply:?}");
        };
        assert_eq!(made["snapshot"]["ok"], false, "{made}");
        assert_eq!(made["snapshot"]["error"]["code"], "io", "{made}");
        assert!(
            made["snapshot"]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("could not write the snapshot"),
            "{made}"
        );
        assert!(vanish.is_dir());
        let parts: Vec<_> = std::fs::read_dir(&*dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().ends_with(".part"))
            .collect();
        assert!(parts.is_empty(), "{parts:?}");
        // Without --snapshot, the canvas's answer is printed as it came.
        assert!(matches!(plain_apply, Output::Passed(_)));
        assert_eq!(plain_apply.line().unwrap(), applied);
        assert!(matches!(plain_patch, Output::Passed(_)));
        assert_eq!(plain_patch.line().unwrap(), patched);

        let calls = canvas.join().unwrap();
        let sent: Vec<(&str, &str)> = calls
            .iter()
            .map(|call| {
                (
                    call["request"]["command"].as_str().unwrap(),
                    call["request"]["board"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            sent,
            [
                ("board_apply", "busy"),
                ("snapshot", "busy"),
                ("board_apply", "vanish"),
                ("snapshot", "vanish"),
                ("board_apply", "plain"),
                ("board_patch", "plain"),
            ]
        );
    }

    #[test]
    fn a_snapshot_path_no_file_can_be_written_to_is_refused_before_the_document_is_read_or_anything_sent()
     {
        let dir = TestDir::new("board-snapshot-refused");
        // No canvas listens, and the document is not there: the path is refused first.
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("nobody.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let gone = dir.join("gone.json");
        let gone = gone.to_str().unwrap();
        let directory = dir.to_str().unwrap();
        let nowhere = dir.join("gone").join("look.png");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Notes").unwrap();
        for (line, says) in [
            (
                &[
                    "board",
                    "apply",
                    "plan",
                    "--file",
                    gone,
                    "--snapshot",
                    directory,
                ][..],
                "it is a directory",
            ),
            (
                &[
                    "board",
                    "patch",
                    "plan",
                    "--file",
                    gone,
                    "--snapshot",
                    nowhere.to_str().unwrap(),
                ][..],
                "its directory is not there",
            ),
            (
                &[
                    "show",
                    notes.to_str().unwrap(),
                    "--snapshot",
                    &format!("{directory}/"),
                ][..],
                "it names a directory",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::Io, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains("cannot write the snapshot")
                    && failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn show_with_snapshot_adds_the_picture_of_the_board_to_what_it_says_each_file_became() {
        let dir = TestDir::new("show-snapshot");
        let socket = dir.join("c.sock");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Notes").unwrap();
        let look = dir.join("look.png");
        let png = b"\x89PNG not really".to_vec();
        let canvas_png = png.clone();
        let canvas = canvas_by_command(&socket, 3, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "content_has" => json!({"ok": true, "result": {"lacking": []}}).to_string(),
                "board_apply" => json!({"ok": true, "result": {"board": "show", "revision": 1, "created": true, "changed": true}}).to_string(),
                "snapshot" => taken(&canvas_png),
                other => panic!("the command line sent `{other}`"),
            }
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "show",
                notes.to_str().unwrap(),
                "--snapshot",
                look.to_str().unwrap(),
            ]),
            &env,
        );

        let Answer::Done(result) = output.answer() else {
            panic!("not shown: {output:?}");
        };
        assert_eq!(result["files"][0]["item"], "notes", "{result}");
        assert_eq!(result["snapshot"]["ok"], true, "{result}");
        assert_eq!(result["snapshot"]["result"]["path"], look.to_str().unwrap());
        assert_eq!(std::fs::read(&look).unwrap(), png);
        let commands: Vec<String> = canvas
            .join()
            .unwrap()
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(commands, ["content_has", "board_apply", "snapshot"]);
    }

    #[test]
    fn show_puts_both_files_on_the_board_show_in_one_call_and_says_what_each_became() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = TestDir::new("show");
        let socket = dir.join("c.sock");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Where we are").unwrap();
        let plot = dir.join("plot.png");
        let png = b"\x89PNG\r\n\x1a\nthe plot";
        std::fs::write(&plot, png).unwrap();
        let notes_hash = ContentHash::of(b"# Where we are").to_string();
        let plot_hash = ContentHash::of(png).to_string();
        let refusal = r#"{"ok": false, "error": {"code": "bad_document", "message": "the document has a problem, and nothing was changed: items[1]: the image does not decode", "hint": "h", "problems": [{"at": "items[1]", "item": "plot", "code": "bad_content", "message": "the image does not decode", "hint": "h"}]}}"#;
        let (asked, applied) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let lacking = json!([notes_hash, plot_hash]);
        // The store lacks both files the first time, and holds them from then on; the third board is refused, as a
        // canvas refuses an image it cannot decode.
        let canvas = canvas_by_command(&socket, 8, move |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "content_has" if asked.fetch_add(1, Ordering::SeqCst) == 0 => {
                    json!({"lacking": lacking})
                }
                "content_has" => json!({"lacking": []}),
                "content_put" => json!({"hash": "", "size": 0}),
                "board_apply" => match applied.fetch_add(1, Ordering::SeqCst) {
                    0 => json!({"board": "show", "revision": 1, "created": true, "changed": true}),
                    1 => {
                        json!({"board": "show", "revision": 1, "created": false, "changed": false})
                    }
                    _ => return refusal.to_owned(),
                },
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let (notes, plot) = (notes.to_str().unwrap(), plot.to_str().unwrap());

        let first = run(&args(&["show", notes, plot]), &env);
        let again = run(&args(&["show", notes, plot]), &env);
        let refused = run(
            &args(&[
                "show",
                notes,
                plot,
                "--board",
                "review",
                "--title",
                "The review",
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "content_has",
                "content_put",
                "content_put",
                "board_apply",
                "content_has",
                "board_apply",
                "content_has",
                "board_apply"
            ],
            "each file travels once"
        );
        assert_eq!(
            calls[3],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "board_apply",
                "board": "show",
                "items": [
                    {"id": "notes", "title": "notes.md", "content": {"kind": "markdown", "hash": notes_hash}},
                    {"id": "plot", "title": "plot.png", "content": {"kind": "image", "hash": plot_hash}}
                ],
                "show": true
            }})
        );
        assert_eq!(calls[5], calls[3], "the same call again");
        assert_eq!(
            (&calls[7]["request"]["board"], &calls[7]["request"]["title"]),
            (&json!("review"), &json!("The review"))
        );
        let files = json!([
            {"file": notes, "item": "notes", "kind": "markdown"},
            {"file": plot, "item": "plot", "kind": "image"}
        ]);
        assert_eq!(
            first.answer(),
            &Answer::Done(
                json!({"board": "show", "revision": 1, "created": true, "changed": true, "files": files})
            )
        );
        assert_eq!(
            again.answer(),
            &Answer::Done(
                json!({"board": "show", "revision": 1, "created": false, "changed": false, "files": files})
            )
        );
        assert!(!refused.is_ok());
        assert_eq!(refused.line().unwrap(), refusal, "a refusal as it came");
    }

    #[test]
    fn code_and_diff_send_their_view_once_by_its_hash_apply_their_board_and_say_what_they_showed() {
        use std::collections::HashSet;
        use std::sync::Mutex;

        use symbios_canvas_protocol::{LineWords, read_code};

        let dir = TestDir::new("code-kit");
        let socket = dir.join("c.sock");
        let (main, old) = (dir.join("main.rs"), dir.join("old.rs"));
        std::fs::write(&main, "fn main() {}\n").unwrap();
        std::fs::write(&old, "fn a() {}\n").unwrap();
        // The store lacks a content the first time it is asked about, and holds it from then on.
        let seen = Mutex::new(HashSet::new());
        let canvas = canvas_by_command(&socket, 8, move |call| {
            let request = &call["request"];
            let result = match request["command"].as_str().unwrap() {
                "content_has" => {
                    let mut seen = seen.lock().unwrap();
                    let lacking: Vec<&Value> = request["hashes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|hash| seen.insert(hash.to_string()))
                        .collect();
                    json!({"lacking": lacking})
                }
                "content_put" => json!({"hash": "", "size": 0}),
                "board_apply" => {
                    json!({"board": request["board"], "revision": 1, "created": true, "changed": true})
                }
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let (main, old) = (main.to_str().unwrap(), old.to_str().unwrap());

        let first = run(&args(&["code", main, "--mark", "1"]), &env);
        let again = run(&args(&["code", main, "--mark", "1"]), &env);
        let diffed = run(&args(&["diff", old, main]), &env);

        let calls = canvas.join().unwrap();
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "content_has",
                "content_put",
                "board_apply",
                "content_has",
                "board_apply",
                "content_has",
                "content_put",
                "board_apply"
            ],
            "each view travels once"
        );
        let put: Bytes = serde_json::from_value(calls[1]["request"]["bytes"].clone()).unwrap();
        let view = read_code(&put.0).unwrap();
        let hash = ContentHash::of(&put.0).to_string();
        assert_eq!(view.marks.len(), 1);
        let LineWords::Spans(spans) = &view.lines[0].words else {
            panic!("not coloured: {view:?}");
        };
        assert_eq!(
            (spans[0].color.as_deref(), spans[2].color.as_deref()),
            (Some("purple"), Some("blue"))
        );
        assert_eq!(
            calls[2]["request"],
            json!({
                "command": "board_apply",
                "board": "code",
                "items": [{"id": "main", "title": "main.rs", "content": {"kind": "code", "hash": hash}}],
                "show": true
            })
        );
        assert_eq!(calls[4], calls[2], "the same call again");
        let file = json!({"path": main, "item": "main", "lines": [1, 1], "language": "rust"});
        assert_eq!(
            first.answer(),
            &Answer::Done(
                json!({"board": "code", "revision": 1, "created": true, "changed": true, "file": file})
            )
        );
        assert_eq!(first.answer(), again.answer());
        let diff_put: Bytes = serde_json::from_value(calls[6]["request"]["bytes"].clone()).unwrap();
        let diff_view = read_code(&diff_put.0).unwrap();
        assert!(diff_view.diff);
        assert_eq!(diff_view.lines.len(), 2);
        assert_eq!(
            (
                &calls[7]["request"]["board"],
                &calls[7]["request"]["items"][0]["title"]
            ),
            (&json!("diff"), &json!("old.rs -> main.rs"))
        );
        let diff = json!({
            "old": old, "new": main, "item": "main", "added": 1, "removed": 1, "hunks": 1, "same": false,
            "identical": false, "whole": false
        });
        assert_eq!(
            diffed.answer(),
            &Answer::Done(
                json!({"board": "diff", "revision": 1, "created": true, "changed": true, "diff": diff})
            )
        );
    }

    #[test]
    fn help_names_chart_and_chart_write_writes_its_drawing_without_a_canvas_or_a_session() {
        let Answer::Done(help) = help(&["chart"], &Env::default()) else {
            panic!("no help for `chart`");
        };
        assert_eq!(help["commands"].as_array().unwrap().len(), 1);
        let text = help.to_string();
        for says in [
            "--kind line|bar|scatter",
            "--write <path>",
            "canvas chart builds --file times.csv",
        ] {
            assert!(text.contains(says), "{says}: {text}");
        }

        let dir = TestDir::new("chart-write-run");
        let table = dir.join("t.csv");
        fs::write(&table, "build,seconds\n0.26.1,48\n0.26.2,41\n").unwrap();
        let out = dir.join("chart.json");
        // No socket and no session: nothing is applied, so neither is needed.
        let env = Env::new(
            [("XDG_RUNTIME_DIR", dir.join("none").into_os_string())],
            None,
        );
        let output = run(
            &args(&[
                "chart",
                "--file",
                table.to_str().unwrap(),
                "--write",
                out.to_str().unwrap(),
            ]),
            &env,
        );

        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(result["file"], out.to_str().unwrap());
        assert_eq!(result["chart"]["kind"], "bar");
        assert_eq!(result["chart"]["do"], json!([{"send": "point"}]));
        assert!(result["chart"].get("item").is_none() && result["chart"].get("sends").is_none());
        assert!(symbios_canvas_protocol::read_draw(&fs::read(&out).unwrap()).is_ok());
        // Without --write, a board is named; with it, none is.
        for line in [
            &["chart", "--file", table.to_str().unwrap()][..],
            &[
                "chart",
                "plot",
                "--file",
                table.to_str().unwrap(),
                "--write",
                out.to_str().unwrap(),
            ][..],
        ] {
            let refused = run(&args(line), &env);
            let Answer::Failed(failure) = refused.answer() else {
                panic!("{line:?}: {:?}", refused.answer());
            };
            assert_eq!(failure.code, Code::BadArguments, "{line:?}: {failure:?}");
        }
        let unwritten = run(
            &args(&["chart", "plot", "--file", table.to_str().unwrap()]),
            &env,
        );
        assert!(
            !unwritten.is_ok(),
            "without --write, the board needs a session"
        );
    }

    #[test]
    fn help_names_code_and_diff_with_what_each_takes() {
        for (name, takes) in [("code", "--mark <n>|<a>-<b>"), ("diff", "--context <n>")] {
            let Answer::Done(help) = help(&[name], &Env::default()) else {
                panic!("no help for `{name}`");
            };
            let text = help.to_string();
            assert!(text.contains(takes), "{name}: {text}");
            assert!(text.contains(&format!("canvas {name} ")), "{name}: {text}");
        }
    }

    #[test]
    fn help_slides_says_how_a_deck_is_cut_and_turned_and_slides_without_a_session_applies_nothing()
    {
        let Answer::Done(help) = help(&["slides"], &Env::default()) else {
            panic!("no help for `slides`");
        };
        assert_eq!(help["commands"].as_array().unwrap().len(), 1);
        let text = help.to_string();
        for says in [
            "canvas slides <board> (--file <path> | --stdin)",
            "`. . .`",
            "ArrowRight",
            "`slide`",
            "slide=4",
            "The same file again changes nothing",
            "At most 200 pages",
            "the answer's `cut`",
            "stays in the page, drawn as a rule",
            "Back takes a press for each 64th it is past them",
            "canvas slides talk --file talk.md --show",
        ] {
            assert!(text.contains(says), "{says}: {text}");
        }

        let dir = TestDir::new("slides-run");
        let deck = dir.join("deck.md");
        fs::write(&deck, "# One\n\n---\n\n# Two\n").unwrap();
        let env = Env::new(
            [("XDG_RUNTIME_DIR", dir.join("none").into_os_string())],
            None,
        );
        let unapplied = run(
            &args(&["slides", "talk", "--file", deck.to_str().unwrap()]),
            &env,
        );
        assert!(!unapplied.is_ok(), "the board needs a session");
        let refused = run(&args(&["slides", "--file", deck.to_str().unwrap()]), &env);
        let Answer::Failed(failure) = refused.answer() else {
            panic!("{:?}", refused.answer());
        };
        assert_eq!(failure.code, Code::BadArguments, "{failure:?}");
    }

    #[test]
    fn help_guitar_names_its_boards_and_its_quiz_with_what_each_takes_and_guitar_alone_names_them_too()
     {
        let Answer::Done(help) = help(&["guitar"], &Env::default()) else {
            panic!("no help for `guitar`");
        };
        let names: Vec<&str> = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command["name"].as_str().unwrap())
            .collect();
        let text = help.to_string();
        let alone = run(&args(&["guitar"]), &Env::default());

        assert_eq!(
            names,
            [
                "guitar chord",
                "guitar scale",
                "guitar circle",
                "guitar progression",
                "guitar metronome",
                "guitar quiz"
            ]
        );
        for takes in [
            "canvas guitar chord <board> <chord>... [--all] [--left-handed]",
            "canvas guitar scale <board> <root> [<scale>...] [--frets <last>] [--degrees] [--left-handed]",
            "canvas guitar circle <board> [<key>...]",
            "canvas guitar progression <board> (<bars> | --file <path>) [--key <key>] [--tempo <bpm>]",
            "canvas guitar metronome [--tempo <bpm>] [--beats <n>] [--no-accent] [--board <board>]",
            "canvas guitar quiz <board> [<chord>...] [--ask name|find|key]... [--key <key>]... [--questions <n>]",
        ] {
            assert!(text.contains(takes), "{takes}: {text}");
        }
        assert_eq!(failure(&alone).code, Code::UnknownCommand);
        assert!(
            failure(&alone).message.contains(
                "`guitar` needs one of: chord, scale, circle, progression, metronome, quiz"
            ),
            "{}",
            failure(&alone).message
        );
    }

    #[test]
    fn a_guitar_board_goes_up_in_one_apply_and_its_answer_adds_what_it_shows_and_a_word_that_is_no_chord_sends_nothing()
     {
        let dir = TestDir::new("guitar-kit");
        let socket = dir.join("c.sock");
        // The store holds every content already: each board is one look at the store and one apply.
        let canvas = canvas_by_command(&socket, 6, |call| {
            let request = &call["request"];
            let result = match request["command"].as_str().unwrap() {
                "content_has" => json!({"lacking": []}),
                "board_apply" => {
                    json!({"board": request["board"], "revision": 1, "created": true, "changed": true})
                }
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let refused = run(&args(&["guitar", "chord", "song", "A7", "H7"]), &env);
        let chord = run(
            &args(&["guitar", "chord", "song", "A7", "D/F#", "--show"]),
            &env,
        );
        let scale = run(
            &args(&["guitar", "scale", "neck", "A", "minor", "pentatonic"]),
            &env,
        );
        let circle = run(&args(&["guitar", "circle", "keys", "F#", "minor"]), &env);

        let calls = canvas.join().unwrap();
        let commands: Vec<&str> = calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "content_has",
                "board_apply",
                "content_has",
                "board_apply",
                "content_has",
                "board_apply"
            ]
        );
        assert_eq!(failure(&refused).code, Code::BadArguments);
        assert!(
            failure(&refused).message.contains("`H7` is no chord"),
            "{}",
            failure(&refused).message
        );
        let applied = &calls[1]["request"];
        assert_eq!(
            (&applied["board"], &applied["title"], &applied["show"]),
            (&json!("song"), &json!("A7 D/F#"), &json!(true))
        );
        assert_eq!(
            applied["items"][1]["caption"],
            "D major over F sharp: D F# A"
        );
        assert!(applied["items"][1]["content"]["hash"].is_string());
        let Answer::Done(chord) = chord.answer() else {
            panic!("{:?}", chord.answer());
        };
        assert_eq!(
            (&chord["board"], &chord["chords"][1]["frets"]),
            (&json!("song"), &json!("2x0232"))
        );
        let Answer::Done(scale) = scale.answer() else {
            panic!("{:?}", scale.answer());
        };
        assert_eq!(scale["scale"]["notes"], json!(["A", "C", "D", "E", "G"]));
        let Answer::Done(circle) = circle.answer() else {
            panic!("{:?}", circle.answer());
        };
        assert_eq!(
            (&circle["board"], &circle["circle"]["key"]),
            (&json!("keys"), &json!("F# minor"))
        );
    }

    #[test]
    fn show_without_a_file_a_session_or_a_board_that_is_an_id_or_with_a_file_that_is_not_there_sends_nothing()
     {
        let dir = TestDir::new("show-refused");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Notes").unwrap();
        let gone = dir.join("gone.png");
        let (notes, gone) = (notes.to_str().unwrap(), gone.to_str().unwrap());
        // No canvas listens: each is refused before any call.
        let socket = dir.join("nobody.sock").into_os_string();
        let session = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let none = Env::new([("CANVAS_SOCKET", socket)], None);

        let no_file = run(&args(&["show", "--board", "review"]), &session);
        let bad_board = run(&args(&["show", notes, "--board", "a/b"]), &session);
        let sessionless = run(&args(&["show", notes]), &none);
        let missing = run(&args(&["show", notes, gone]), &session);

        assert_eq!(failure(&no_file).code, Code::BadArguments);
        assert!(
            failure(&no_file).message.contains("needs <file>..."),
            "{}",
            failure(&no_file).message
        );
        assert_eq!(failure(&bad_board).code, Code::BadId);
        assert_eq!(
            (
                failure(&sessionless).code,
                failure(&sessionless).message.as_str()
            ),
            (
                Code::SessionRequired,
                "`board_apply` needs a session, and the request names none"
            )
        );
        let missing = failure(&missing);
        assert_eq!(missing.code, Code::BadDocument);
        let found: Vec<(&str, Option<&str>, Code)> = missing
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
        assert_eq!(found, [("items[1]", Some("gone"), Code::Io)]);
        assert!(missing.message.contains(gone), "{}", missing.message);
    }

    /// An event as a canvas writes it in a page, of session `s1`, by the person.
    fn event(seq: u64, board: &str, kind: &str, payload: Value) -> Value {
        json!({"seq": seq, "time": 1_765_400_000.5, "session": "s1", "board": board, "by": "person", "kind": kind,
               "payload": payload})
    }

    /// What a choice's button on board `board` sends, with `answer` and the ask's token `asked`, as a canvas writes it
    /// in a page, by `by`.
    fn sent(seq: u64, board: &str, by: &str, answer: &str, asked: &str) -> Value {
        let mut sent = event(
            seq,
            board,
            "send",
            json!({"what": "answer", "values": {"answer": answer, "asked": asked}, "item": "choice-2",
                   "label": "Not yet"}),
        );
        sent["by"] = json!(by);
        sent
    }

    #[test]
    fn ask_with_wait_applies_the_question_anew_at_once_and_reads_on_from_since_for_this_asks_own_answer()
     {
        use std::sync::{Arc, Mutex};

        let dir = TestDir::new("ask-wait");
        let socket = dir.join("c.sock");
        let question = dir.join("question.json");
        std::fs::write(
            &question,
            r#"{"question": "Ship it?", "choices": ["Yes", {"value": "no", "label": "Not yet"}]}"#,
        )
        .unwrap();
        // The token the board is applied with, which the board's sends name.
        let token: Arc<Mutex<String>> = Arc::default();
        let applied = Arc::clone(&token);
        // The board first, at once; then, as the command waits from `--since`, a page of what is not this ask's
        // answer: an earlier ask's on the board, a press on another board, a `send` by the agent, a blank answer and
        // this ask's answer on another board; then the answer; then the answer alone, read once more.
        let canvas = canvas_by_command(&socket, 4, move |call| {
            let asked = applied.lock().unwrap().clone();
            let result = match call["request"]["command"].as_str().unwrap() {
                "board_apply" => {
                    *applied.lock().unwrap() = call["request"]["state"]["asked"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    json!({"board": "go-ahead", "revision": 2, "created": false, "changed": true})
                }
                "events" if call["request"]["since"] == 41 => json!({
                    "events": [
                        sent(42, "go-ahead", "person", "Yes", "0123456789abcdef"),
                        event(43, "plan", "press", json!({"item": "go", "label": "Go"})),
                        sent(44, "go-ahead", "agent", "no", &asked),
                        sent(45, "go-ahead", "person", " ", &asked),
                        sent(46, "plan", "person", "no", &asked)
                    ],
                    "next": 46,
                    "dropped": 0
                }),
                "events" => json!({
                    "events": [sent(47, "go-ahead", "person", "no", &asked)],
                    "next": 47,
                    "dropped": 0
                }),
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "ask",
                "go-ahead",
                "--file",
                question.to_str().unwrap(),
                "--wait",
                "20",
                "--since",
                "41",
            ]),
            &env,
        );
        let calls = canvas.join().unwrap();
        let requests: Vec<Value> = calls.iter().map(|call| call["request"].clone()).collect();
        let asked = token.lock().unwrap().clone();
        assert_eq!(requests[0]["command"], "board_apply", "the board at once");
        assert_eq!(requests[0]["title"], "Ship it?");
        assert_eq!(
            requests[0]["reset_state"], true,
            "the answer starts again empty, and the token is the new one"
        );
        assert_eq!(requests[0]["state"], json!({"answer": "", "asked": asked}));
        assert_eq!(requests[0].get("show"), None);
        assert_eq!(
            (&requests[1]["command"], &requests[1]["since"]),
            (&json!("events"), &json!(41)),
            "the log read from `--since`"
        );
        let waits = requests[1]["wait_secs"].as_u64().unwrap();
        assert!((19..=20).contains(&waits), "{waits}");
        assert_eq!(
            requests[2]["since"], 46,
            "the events on the way are passed over"
        );
        assert!(requests[2]["wait_secs"].as_u64().unwrap() <= waits);
        assert_eq!(
            (&requests[1]["peek"], &requests[2]["peek"]),
            (&json!(true), &json!(true)),
            "the events read past are left unread"
        );
        assert_eq!(
            requests[3],
            json!({"command": "events", "since": 46, "wait_secs": 0, "until": 47}),
            "the answer read once more, alone, and given"
        );
        let Answer::Done(result) = output.answer() else {
            panic!("not asked: {output:?}");
        };
        assert_eq!(
            result,
            &json!({
                "board": "go-ahead",
                "revision": 2,
                "created": false,
                "changed": true,
                "question": {"asked": asked, "choices": [
                    {"item": "choice-1", "value": "Yes", "label": "Yes"},
                    {"item": "choice-2", "value": "no", "label": "Not yet"}
                ]},
                "answer": sent(47, "go-ahead", "person", "no", &asked),
                "next": 47
            }),
            "`next`: the answer's number, to read on from"
        );
    }

    /// A page of `count` presses on board `plan` after the event `after`, and its `next`, as [`events_page`] gives it.
    fn presses(after: u64, count: u64) -> (Vec<Value>, u64) {
        let events = (after + 1..=after + count)
            .map(|seq| event(seq, "plan", "press", json!({"item": "go", "label": "Go"})))
            .collect();
        (events, after + count)
    }

    /// What [`first_answer`] gives from `since`, for an answer that is the event numbered `answer`, with `pages` the
    /// pages a canvas gives in turn and `left` the milliseconds left before each; and the `since` and `wait_secs` of
    /// each page it asked for.
    fn read_for_answer(
        since: u64,
        pages: Vec<(Vec<Value>, u64)>,
        left: &[u64],
        answer: u64,
    ) -> (Value, Vec<(u64, u32)>) {
        let (mut pages, mut left) = (pages.into_iter(), left.iter());
        let mut asked = Vec::new();
        let found = first_answer(
            |since, wait_secs| {
                asked.push((since, wait_secs));
                Ok(pages.next().expect("a page past the last one is read"))
            },
            || {
                Duration::from_millis(
                    *left
                        .next()
                        .expect("the time is asked for past the last page"),
                )
            },
            since,
            |event| event["seq"] == answer,
        )
        .unwrap()
        .0;
        (found, asked)
    }

    #[test]
    fn a_wait_says_where_to_read_on_from_its_answer_or_its_last_page() {
        // An answer before the end of its page: read on from it, so that what came after it is read again.
        let page = || Ok((vec![json!({"seq": 42}), json!({"seq": 43})], 43));
        let (found, next) = first_answer(
            |_, _| page(),
            || Duration::ZERO,
            41,
            |event| event["seq"] == 42,
        )
        .unwrap();
        assert_eq!((found["seq"].as_u64(), next), (Some(42), 42));
        // None: read on from the last page's `next`.
        let (found, next) = first_answer(|_, _| page(), || Duration::ZERO, 41, |_| false).unwrap();
        assert_eq!((found, next), (Value::Null, 43));
    }

    #[test]
    fn a_wait_reads_on_while_its_time_lasts_each_page_waiting_for_the_time_left_and_takes_the_first_answer()
     {
        let full = MAX_EVENTS_PAGE as u64;
        let (found, asked) = read_for_answer(
            41,
            vec![
                presses(41, full),
                presses(41 + full, 3),
                (Vec::new(), 44 + full),
                presses(44 + full, 2),
            ],
            &[150_000, 19_200, 1_000, 300],
            46 + full,
        );

        assert_eq!(found["seq"], 46 + full, "{found}");
        assert_eq!(
            asked,
            [
                (41, MAX_WAIT_SECS),
                (41 + full, 20),
                (44 + full, 1),
                (44 + full, 1)
            ],
            "each page from the one before's `next`, waiting for the time left in whole seconds rounded up, at most \
             110"
        );
    }

    #[test]
    fn once_its_time_is_up_a_wait_still_reads_what_the_log_holds_up_to_a_page_that_is_not_full() {
        let full = MAX_EVENTS_PAGE as u64;
        // The time is up as the first page is asked for: the answer is in the third.
        let (late, late_asked) = read_for_answer(
            0,
            vec![presses(0, full), presses(full, full), presses(2 * full, 5)],
            &[0, 0, 0],
            2 * full + 3,
        );
        // No answer: the first page that is not full once the time is up ends the reading.
        let (none, none_asked) =
            read_for_answer(7, vec![presses(7, 2), presses(9, full - 1)], &[200, 0], 5);
        // A full page that does not move on, as from a canvas that misreads, ends it as well.
        let (stuck, stuck_asked) =
            read_for_answer(0, vec![presses(0, full), presses(0, full)], &[0, 0], 5000);
        // A `since` past the newest event reads as 0, as the canvas reads it: the reading goes on from `next`.
        let (cleared, cleared_asked) = read_for_answer(
            5000,
            vec![presses(0, full), presses(full, 1)],
            &[0, 0],
            full + 1,
        );

        assert_eq!(late["seq"], 2 * full + 3, "{late}");
        assert_eq!(late_asked, [(0, 0), (full, 0), (2 * full, 0)]);
        assert_eq!(none, Value::Null);
        assert_eq!(none_asked, [(7, 1), (9, 0)]);
        assert_eq!(stuck, Value::Null);
        assert_eq!(stuck_asked, [(0, 0), (full, 0)]);
        assert_eq!(cleared["seq"], full + 1, "{cleared}");
        assert_eq!(cleared_asked, [(5000, 0), (full, 0)]);
    }

    #[test]
    fn events_that_keep_coming_keep_a_wait_no_longer_than_its_time_and_a_page() {
        // As from a slider whose `when` sends: two events in every page, and 100 ms gone by each.
        let pages: Vec<(Vec<Value>, u64)> = (0..30).map(|page| presses(2 * page, 2)).collect();
        let left: Vec<u64> = (0..30)
            .map(|page: u64| 2000_u64.saturating_sub(100 * page))
            .collect();

        let (found, asked) = read_for_answer(0, pages, &left, 1000);

        assert_eq!(found, Value::Null);
        assert_eq!(
            asked.len(),
            21,
            "20 pages while the time lasts, and one once it is up: {asked:?}"
        );
        assert_eq!(asked.last(), Some(&(40, 0)));
    }

    #[test]
    fn ask_without_wait_applies_the_question_at_once_and_its_answer_comes_as_an_event() {
        let dir = TestDir::new("ask-at-once");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 1, |call| {
            assert_eq!(call["request"]["command"], "board_apply");
            json!({"ok": true, "result": {"board": "name", "revision": 1, "created": true, "changed": true}})
                .to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        )
        .with_input(br#"{"question": "Your name?", "field": {"label": "Name"}}"#.to_vec());

        let output = run(&args(&["ask", "name", "--stdin", "--show"]), &env);

        let calls = canvas.join().unwrap();
        assert_eq!(
            (
                &calls[0]["request"]["show"],
                &calls[0]["request"]["reset_state"]
            ),
            (&json!(true), &json!(true))
        );
        let asked = &calls[0]["request"]["state"]["asked"];
        assert_eq!(
            calls[0]["request"]["state"],
            json!({"answer": "", "sent": "", "asked": asked})
        );
        assert_eq!(
            output.answer(),
            &Answer::Done(json!({
                "board": "name",
                "revision": 1,
                "created": true,
                "changed": true,
                "question": {
                    "asked": asked,
                    "field": {"item": "field", "lines": 1, "label": "Name"},
                    "send": "send"
                }
            }))
        );
    }

    #[test]
    fn ask_with_a_wait_out_of_range_a_since_without_a_wait_or_a_question_with_a_problem_sends_nothing()
     {
        let dir = TestDir::new("ask-refused");
        let question = dir.join("question.json");
        std::fs::write(&question, r#"{"question": "Q?", "choices": ["Yes"]}"#).unwrap();
        let faulty = dir.join("faulty.json");
        std::fs::write(&faulty, r#"{"question": "Q?", "choices": ["Yes", "Yes"]}"#).unwrap();
        let (question, faulty) = (question.to_str().unwrap(), faulty.to_str().unwrap());
        // No canvas listens: each is refused before any call.
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("nobody.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        for (line, says) in [
            (
                &["ask", "q", "--file", question, "--wait", "0"][..],
                "`--wait` is a number of seconds from 1 to 110",
            ),
            (
                &["ask", "q", "--file", question, "--wait", "111"][..],
                "`--wait` is a number of seconds from 1 to 110",
            ),
            (
                &["ask", "q", "--file", question, "--since", "3"][..],
                "is given without `--wait`",
            ),
            (
                &["ask", "q", "--file", faulty, "--wait", "5"][..],
                "`choices[1]` has the value of `choices[0]`",
            ),
            (
                &["ask", "q"][..],
                "needs its content: --file <path>, or --stdin",
            ),
            (
                &["ask", "q", "--file", question, "--stdin"][..],
                "takes one of --file and --stdin",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::BadArguments, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn help_ask_says_what_a_question_is_how_to_wait_for_its_answer_and_how_to_take_it_back() {
        for line in [
            &["help", "ask"][..],
            &["ask", "-h"][..],
            &["ask", "q", "--help"][..],
        ] {
            let output = run(&args(line), &Env::default());
            let Answer::Done(result) = output.answer() else {
                panic!("{line:?}: {:?}", output.answer());
            };
            let commands = result["commands"].as_array().unwrap();
            assert_eq!(commands.len(), 1, "{line:?}");
            let ask = &commands[0];
            assert_eq!(ask["name"], "ask");
            assert_eq!(
                ask["usage"],
                "canvas ask <board> (--file <path> | --stdin) [--wait <secs>] [--since <n>] [--show] \
                 [--snapshot <path>] [--session <session>]"
            );
            assert_eq!(
                ask["example"],
                "canvas ask go-ahead --file question.json --wait 100"
            );
            let does = ask["does"].as_str().unwrap();
            for says in [
                "\"choices\": [\"Yes\", \"No\", {\"value\": \"later\", \"label\": \"Not now\"}]",
                "\"field\": {\"lines\": 3",
                "`bad_arguments`",
                "`what` is `answer`",
                "its value `asked` holds the ask's own token",
                "`values.asked` the ask's token",
                "another `send` with the same `asked`, so read on from the answer's `seq`",
                "adds `question`: the ask's `asked`",
                "--wait <secs>, 1 to 110",
                "the first answer of this ask by the person",
                "passes over a blank answer",
                "adds `answer`",
                "`canvas board remove <board>`",
            ] {
                assert!(does.contains(says), "`{says}` in {does}");
            }
        }
    }

    /// A canvas's answer to `state_get` for board `song` with every value and `clocks`, the clocks named.
    fn state_with_clocks(clocks: &[&str]) -> String {
        let clocks: serde_json::Map<String, Value> = clocks
            .iter()
            .map(|clock| {
                (
                    (*clock).to_owned(),
                    json!({"playing": true, "position": 3, "tempo": 120}),
                )
            })
            .collect();
        json!({"ok": true, "result": {"board": "song", "state": {"bar": 0, "key": "Am"}, "clocks": clocks}})
            .to_string()
    }

    #[test]
    fn snapshot_at_moments_reads_each_at_and_the_state_into_the_request_and_prints_the_frames() {
        let dir = TestDir::new("snapshot-moments");
        let socket = dir.join("c.sock");
        let frame = |x: u32, words: &str| symbios_canvas_protocol::SnapshotFrame {
            x,
            y: 22,
            width: 320,
            height: 200,
            band: 22,
            words: words.into(),
        };
        let strip = serde_json::to_string(&Answer::done(SnapshotTaken {
            png: Bytes(b"\x89PNG strip".to_vec()),
            width: 960,
            height: 222,
            revision: 4,
            drawn_at: Some(1_765_400_000_125_000),
            moments: Some(3),
            frames: vec![
                frame(0, "song 0, bar=2, key=A minor"),
                frame(320, "song 4, bar=2, key=A minor"),
                frame(640, "song -4, bar=2, key=A minor"),
            ],
            items: None,
        }))
        .unwrap();
        let canvas = canvas_by_command(&socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "state_get" => state_with_clocks(&["song"]),
                "snapshot" => strip.clone(),
                other => panic!("the command line sent `{other}`"),
            }
        });
        let out = dir.join("strip.png");

        let output = run(
            &args(&[
                "snapshot",
                "song",
                "--out",
                out.to_str().unwrap(),
                "--size",
                "320x200",
                "--at",
                "0",
                "--state",
                "bar=2",
                "--at=song=4",
                "--at",
                "-4",
                "--state",
                "key=A minor",
            ]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert!(output.is_ok(), "{:?}", output.answer());
        // The board is asked once, for its clocks and the types of its values.
        assert_eq!(
            calls[0]["request"],
            json!({"command": "state_get", "board": "song"})
        );
        let state = json!({"bar": 2, "key": "A minor"});
        assert_eq!(
            calls[1],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "snapshot",
                "board": "song",
                "size": {"width": 320, "height": 200},
                "moments": [
                    {"clocks": {"song": 0}, "state": state},
                    {"clocks": {"song": 4}, "state": state},
                    {"clocks": {"song": -4}, "state": state}
                ]
            }})
        );
        let Answer::Done(printed) = output.answer() else {
            panic!("not taken: {output:?}");
        };
        assert_eq!(printed["moments"], 3);
        assert_eq!(printed["width"], 960);
        assert_eq!(
            printed["frames"][2],
            json!({"x": 640, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song -4, bar=2, key=A minor"})
        );
        assert_eq!(printed["path"], out.to_str().unwrap());
        assert_eq!(std::fs::read(&out).unwrap(), b"\x89PNG strip");
    }

    #[test]
    fn snapshot_at_named_clocks_asks_nothing_first_and_with_state_alone_draws_one_moment() {
        let dir = TestDir::new("snapshot-named");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 3, |call| {
            match call["request"]["command"].as_str().unwrap() {
                "state_get" => state_with_clocks(&["song", "talk"]),
                "snapshot" => serde_json::to_string(&Answer::done(SnapshotTaken {
                    png: Bytes(b"\x89PNG".to_vec()),
                    width: 64,
                    height: 32,
                    revision: 1,
                    drawn_at: None,
                    moments: Some(1),
                    frames: Vec::new(),
                    items: None,
                }))
                .unwrap(),
                other => panic!("the command line sent `{other}`"),
            }
        });
        let out = dir.join("now.png");
        let out = out.to_str().unwrap();

        let named = run(
            &args(&[
                "snapshot", "song", "--out", out, "--at", "song=8", "--at", "talk=2.5",
            ]),
            &session_env(&socket),
        );
        let state = run(
            &args(&["snapshot", "song", "--out", out, "--state", "bar=3"]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert!(named.is_ok() && state.is_ok(), "{named:?} {state:?}");
        assert_eq!(
            calls[0]["request"]["moments"],
            json!([{"clocks": {"song": 8}}, {"clocks": {"talk": 2.5}}])
        );
        assert_eq!(calls[1]["request"]["command"], "state_get");
        assert_eq!(
            calls[2]["request"]["moments"],
            json!([{"state": {"bar": 3}}])
        );
        let Answer::Done(printed) = state.answer() else {
            panic!("not taken");
        };
        assert_eq!(
            printed,
            &json!({"path": out, "width": 64, "height": 32, "revision": 1, "moments": 1})
        );
    }

    #[test]
    fn a_bare_at_on_a_board_of_no_clock_or_of_several_and_a_state_it_does_not_declare_are_refused_before_the_picture()
     {
        let dir = TestDir::new("snapshot-bare");
        let socket = dir.join("c.sock");
        let clocks: [&[&str]; 3] = [&[], &["song", "talk"], &["song"]];
        let answers: Vec<String> = clocks
            .iter()
            .map(|clocks| state_with_clocks(clocks))
            .collect();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let canvas = canvas_by_command(&socket, 3, move |call| {
            assert_eq!(
                call["request"]["command"], "state_get",
                "no picture is asked for"
            );
            answers[asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst)].clone()
        });
        let out = dir.join("never.png");
        let out = out.to_str().unwrap();
        let snapshot = |line: &[&str]| {
            let mut words = vec!["snapshot", "song", "--out", out];
            words.extend_from_slice(line);
            failure(&run(&args(&words), &session_env(&socket))).clone()
        };

        let none = snapshot(&["--at", "8"]);
        let several = snapshot(&["--at", "8"]);
        let undeclared = snapshot(&["--at", "8", "--state", "tempo=90", "--state", "mood=calm"]);

        canvas.join().unwrap();
        assert_eq!(none.code, Code::BadArguments);
        assert_eq!(
            none.message,
            "board `song` declares no clock, and a bare --at names the board's one clock"
        );
        assert_eq!(several.code, Code::BadArguments);
        assert_eq!(
            several.message,
            "board `song` declares 2 clocks, `song`, `talk`, and a bare --at does not say which"
        );
        assert_eq!(several.hint, "name the clock, such as --at song=8");
        assert_eq!(undeclared.code, Code::NoSuchState);
        assert_eq!(
            undeclared.message,
            "board `song` declares none of `tempo`, `mood` in its state"
        );
        assert!(!std::path::Path::new(out).exists());
    }

    #[test]
    fn snapshot_words_that_give_no_moment_are_refused_before_any_call() {
        let dir = TestDir::new("snapshot-words");
        // No canvas listens: each is refused before any call.
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("nobody.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let out = dir.join("never.png");
        let out = out.to_str().unwrap();
        let seventeen: Vec<String> = (0..=MAX_MOMENTS)
            .map(|beat| format!("--at=song={beat}"))
            .collect();
        let mut many = vec!["snapshot", "song", "--out", out];
        many.extend(seventeen.iter().map(String::as_str));
        for (line, says) in [
            (
                vec!["snapshot", "song", "--out", out, "--at", "song=fast"],
                "`--at song=fast` gives no position",
            ),
            (
                vec!["snapshot", "song", "--out", out, "--at", "song=2000000"],
                "gives no position",
            ),
            (
                vec!["snapshot", "song", "--out", out, "--at", "inf"],
                "gives no position",
            ),
            (
                vec!["snapshot", "song", "--out", out, "--at", "not a clock=4"],
                "not an id",
            ),
            (
                vec!["snapshot", "song", "--out", out, "--state", "bar"],
                "`bar` gives no value",
            ),
            (
                vec![
                    "snapshot", "song", "--out", out, "--state", "bar=1", "--state", "bar=2",
                ],
                "`bar` is given twice",
            ),
            (many, "at most 16 moments, and was given 17 --at"),
        ] {
            let output = run(&args(&line), &env);
            let failure = failure(&output);
            assert!(
                matches!(failure.code, Code::BadArguments | Code::BadId),
                "{line:?}: {failure:?}"
            );
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn help_snapshot_says_how_to_ask_for_moments_and_what_the_answer_adds() {
        let output = run(&args(&["help", "snapshot"]), &Env::default());
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        let snapshot = &result["commands"][0];
        let usage = snapshot["usage"].as_str().unwrap();
        assert!(
            usage.contains("[--at <clock>=<beats>]... [--state <name>=<value>]..."),
            "{usage}"
        );
        let does = snapshot["does"].as_str().unwrap();
        for says in [
            "each --at <clock>=<beats> is one moment",
            "a bare --at <beats> names the board's one clock, `bad_arguments` on a board of none or several",
            "--state <name>=<value>",
            "in every moment, and in the one picture without --at",
            "no cue runs, no value or clock of the board changes, and no event is recorded",
            "One --at, or --state alone, gives one picture, and the answer adds `moments`, 1",
            "Two to 16 --at give one picture of a frame for each",
            "`moments`",
            "`frames`",
            "`too_large`",
        ] {
            assert!(does.contains(says), "`{says}` in {does}");
        }
    }

    #[test]
    fn snapshot_writes_the_picture_to_the_file_and_prints_where_it_is_not_its_bytes() {
        let dir = TestDir::new("snapshot");
        let socket = dir.join("c.sock");
        let png = b"\x89PNG not really".to_vec();
        let line = serde_json::to_string(&Answer::done(SnapshotTaken {
            png: Bytes(png.clone()),
            width: 640,
            height: 480,
            revision: 3,
            // A canvas from before `drawn_at` (canvas #47): the printed answer leaves it out too.
            drawn_at: None,
            moments: None,
            frames: Vec::new(),
            items: None,
        }))
        .unwrap();
        let canvas = stand_in(&socket, &line);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let out = dir.join("plan.png");
        // A file there already is replaced whole.
        std::fs::write(&out, "an older picture").unwrap();

        let output = run(
            &args(&[
                "snapshot",
                "plan",
                "--out",
                out.to_str().unwrap(),
                "--item",
                "note",
                "--size",
                "640x480",
            ]),
            &env,
        );

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(
            sent,
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "snapshot", "board": "plan", "item": "note", "size": {"width": 640, "height": 480}}})
        );
        let Answer::Done(printed) = output.answer() else {
            panic!("not taken: {output:?}");
        };
        assert_eq!(
            printed,
            &json!({"path": out.to_str().unwrap(), "width": 640, "height": 480, "revision": 3})
        );
        assert_eq!(std::fs::read(&out).unwrap(), png);
        let names: Vec<String> = std::fs::read_dir(&*dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|name| !name.ends_with(".part")),
            "{names:?}"
        );
    }

    /// A canvas that answers `connections` calls of `content_get` for the content `served` under the name `named`,
    /// 16 bytes a part, and gives the calls it was sent.
    fn serving(
        socket: &Path,
        connections: usize,
        named: &ContentHash,
        served: &[u8],
    ) -> std::thread::JoinHandle<Vec<Value>> {
        let (named, served) = (named.clone(), served.to_vec());
        canvas_by_command(socket, connections, move |call| {
            let request = &call["request"];
            assert_eq!(request["command"], "content_get", "{call}");
            assert_eq!(request["hash"], json!(named), "{call}");
            assert!(call.get("session").is_none(), "{call}");
            let offset = request.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let from = usize::try_from(offset).unwrap();
            let part = &served[from..served.len().min(from + 16)];
            serde_json::to_string(&Answer::done(ContentRead {
                hash: named.clone(),
                size: served.len() as u64,
                offset,
                bytes: Bytes(part.to_vec()),
            }))
            .unwrap()
        })
    }

    /// The files in `dir` but the socket, by their names.
    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.ends_with(".sock"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn content_get_reads_a_content_part_by_part_checks_it_and_writes_it_to_the_file_out_names() {
        let dir = TestDir::new("content-get");
        let socket = dir.join("c.sock");
        let bytes: Vec<u8> = (0..40_u8).collect();
        let hash = ContentHash::of(&bytes);
        let canvas = serving(&socket, 3, &hash, &bytes);
        let env = Env::new([("CANVAS_SOCKET", socket.clone().into_os_string())], None);
        let out = dir.join("photo.png");
        fs::write(&out, b"an older file").unwrap();

        let output = run(
            &args(&[
                "content",
                "get",
                hash.as_str(),
                "--out",
                out.to_str().unwrap(),
            ]),
            &env,
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            output.answer(),
            &Answer::done(ContentGot {
                hash,
                size: 40,
                path: Some(out.to_string_lossy().into_owned()),
                text: None,
            })
        );
        assert_eq!(fs::read(&out).unwrap(), bytes);
        // Each part is asked for where the last ended, and the first without an offset.
        let offsets: Vec<Option<u64>> = calls
            .iter()
            .map(|call| call["request"].get("offset").and_then(Value::as_u64))
            .collect();
        assert_eq!(offsets, [None, Some(16), Some(32)]);
        assert_eq!(files_in(&dir), ["photo.png"]);
    }

    #[test]
    fn content_get_without_out_prints_a_short_text_and_asks_for_a_file_for_anything_else() {
        let dir = TestDir::new("content-get-text");
        let asked = |name: &str, hash: &ContentHash, served: &[u8], connections: usize| {
            let socket = dir.join(name);
            let canvas = serving(&socket, connections, hash, served);
            let env = Env::new([("CANVAS_SOCKET", socket.into_os_string())], None);
            let output = run(&args(&["content", "get", hash.as_str()]), &env);
            canvas.join().unwrap();
            output
        };

        let words = "Less shine, pl\u{e9}ase.";
        let hash = ContentHash::of(words.as_bytes());
        let printed = asked("a.sock", &hash, words.as_bytes(), 2);
        assert_eq!(
            printed.answer(),
            &Answer::done(ContentGot {
                hash,
                size: words.len() as u64,
                path: None,
                text: Some(words.to_owned()),
            })
        );

        // A picture is no text.
        let picture = [0x89, b'P', b'N', b'G', 0xff, 0xfe];
        let binary = asked("b.sock", &ContentHash::of(&picture), &picture, 1);
        let refusal = failure(&binary);
        assert_eq!(refusal.code, Code::BadArguments);
        assert!(
            refusal.message.contains("no text in UTF-8")
                && refusal.message.contains("--out <path>"),
            "{}",
            refusal.message
        );

        // A long text is refused at its first part, which says how long it is.
        let long = vec![b'a'; MAX_STATE_TEXT_BYTES + 1];
        let hash = ContentHash::of(&long);
        let socket = dir.join("c.sock");
        let (named, size) = (hash.clone(), long.len() as u64);
        let canvas = canvas_by_command(&socket, 1, move |_| {
            serde_json::to_string(&Answer::done(ContentRead {
                hash: named.clone(),
                size,
                offset: 0,
                bytes: Bytes(vec![b'a'; 16]),
            }))
            .unwrap()
        });
        let env = Env::new([("CANVAS_SOCKET", socket.into_os_string())], None);
        let output = run(&args(&["content", "get", hash.as_str()]), &env);
        canvas.join().unwrap();
        let refusal = failure(&output);
        assert_eq!(refusal.code, Code::BadArguments);
        assert!(
            refusal.message.contains("holds 65537 bytes")
                && refusal.message.contains("--out <path>"),
            "{}",
            refusal.message
        );
        assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));
    }

    #[test]
    fn content_get_leaves_no_file_for_a_content_that_does_not_match_its_hash_or_that_the_canvas_refuses()
     {
        let dir = TestDir::new("content-get-refused");
        let out = dir.join("photo.png");
        let line = |hash: &ContentHash| {
            args(&[
                "content",
                "get",
                hash.as_str(),
                "--out",
                out.to_str().unwrap(),
            ])
        };

        // The store's copy was spoiled: its bytes are not those its name is the hash of.
        let hash = ContentHash::of(b"the picture as it was put");
        let socket = dir.join("a.sock");
        let canvas = serving(&socket, 1, &hash, b"spoiled");
        let env = Env::new([("CANVAS_SOCKET", socket.into_os_string())], None);
        let spoiled = run(&line(&hash), &env);
        canvas.join().unwrap();
        let refusal = failure(&spoiled);
        assert_eq!(refusal.code, Code::BadContent);
        assert!(
            refusal.message.contains("does not match its name"),
            "{}",
            refusal.message
        );
        assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));

        // The canvas's own refusal is printed as it came.
        let refused = json!({"ok": false, "error": {"code": "no_such_content",
            "message": "the canvas's store holds no content", "hint": "read it while the log keeps the event",
            "of_a_newer_canvas": true}})
        .to_string();
        let socket = dir.join("b.sock");
        let canvas = stand_in(&socket, &refused);
        let env = Env::new([("CANVAS_SOCKET", socket.into_os_string())], None);
        let output = run(&line(&hash), &env);
        canvas.join().unwrap();
        assert_eq!(output.line().unwrap(), refused);
        assert!(!output.is_ok());
        assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));

        // A word that is no hash, and a file no directory holds, are refused before any call: no canvas runs here.
        let env = Env::new(
            [("CANVAS_SOCKET", dir.join("none.sock").into_os_string())],
            None,
        );
        let no_hash = run(&args(&["content", "get", "photo.png"]), &env);
        assert!(
            failure(&no_hash)
                .message
                .contains("`photo.png` is not a hash"),
            "{}",
            failure(&no_hash).message
        );
        let nowhere = run(
            &args(&[
                "content",
                "get",
                hash.as_str(),
                "--out",
                "/nowhere/at/all/x.png",
            ]),
            &env,
        );
        assert_eq!(failure(&nowhere).code, Code::Io);
        assert!(
            failure(&nowhere)
                .message
                .contains("cannot write the content"),
            "{}",
            failure(&nowhere).message
        );
    }

    #[test]
    fn look_asks_for_a_snapshot_with_look_and_prints_what_it_shows_of_each_item_and_writes_no_file()
    {
        use symbios_canvas_protocol::{Cut, Looked, Seen};

        let dir = TestDir::new("look");
        let items = vec![
            Looked {
                id: Id::new("builds").unwrap(),
                at: Some([8, 40, 1264, 9000]),
                seen: Seen::Part,
                cut: Some(Cut {
                    rows: Some([500, 10_000]),
                    ..Cut::default()
                }),
                drawn: None,
                pixels: None,
            },
            Looked {
                id: Id::new("photo").unwrap(),
                at: None,
                seen: Seen::None,
                cut: None,
                drawn: None,
                pixels: None,
            },
        ];
        let taken = |items: Option<Vec<Looked>>| {
            serde_json::to_string(&Answer::done(SnapshotTaken {
                png: Bytes(b"\x89PNG not really".to_vec()),
                width: 1280,
                height: 800,
                revision: 3,
                drawn_at: Some(1),
                moments: None,
                frames: Vec::new(),
                items,
            }))
            .unwrap()
        };
        // Each command line to a canvas of its own, which answers one call.
        let asked = |name: &str, answer: &str, words: &[&str]| {
            let socket = dir.join(name);
            let canvas = stand_in(&socket, answer);
            let env = Env::new(
                [
                    ("CANVAS_SOCKET", socket.into_os_string()),
                    ("CANVAS_SESSION", "s1".into()),
                ],
                None,
            );
            let output = run(&args(words), &env);
            let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
            (output, sent)
        };

        let (looked, sent) = asked(
            "a.sock",
            &taken(Some(items)),
            &["look", "plan", "--size", "1280x800"],
        );
        // With the picture's file, the answer says the same of the items beside where the file is.
        let out = dir.join("plan.png");
        let (saved, sent_saving) = asked(
            "b.sock",
            &taken(Some(Vec::new())),
            &["snapshot", "plan", "--out", out.to_str().unwrap(), "--look"],
        );
        // A canvas that answers no items to a look it was asked for is not printed as a board without items.
        let (without, _) = asked("c.sock", &taken(None), &["look", "plan"]);

        assert_eq!(
            sent,
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "snapshot", "board": "plan", "size": {"width": 1280, "height": 800}, "look": true}})
        );
        let Answer::Done(printed) = looked.answer() else {
            panic!("no look: {looked:?}");
        };
        assert_eq!(
            printed,
            &json!({"board": "plan", "revision": 3, "width": 1280, "height": 800, "items": [
                {"id": "builds", "at": [8, 40, 1264, 9000], "seen": "part", "cut": {"rows": [500, 10000]}},
                {"id": "photo", "seen": "none"},
            ]})
        );
        assert_eq!(sent_saving["request"]["look"], true, "{sent_saving}");
        let Answer::Done(saved) = saved.answer() else {
            panic!("not saved: {saved:?}");
        };
        assert_eq!(saved["items"], json!([]), "{saved}");
        let Answer::Failed(failure) = without.answer() else {
            panic!("printed: {without:?}");
        };
        assert_eq!(failure.code, Code::Internal);
        let names: Vec<String> = std::fs::read_dir(&*dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.ends_with(".sock"))
            .collect();
        assert_eq!(names, ["plan.png"], "a look writes no file of its own");
    }

    #[test]
    fn a_look_of_two_moments_is_refused_before_any_call() {
        let dir = TestDir::new("look-moments");
        let out = dir.join("song.png");
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("no.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let strip = run(
            &args(&[
                "snapshot",
                "song",
                "--out",
                out.to_str().unwrap(),
                "--look",
                "--at",
                "song=0",
                "--at",
                "song=8",
            ]),
            &env,
        );
        let twice = run(
            &args(&["look", "song", "--at", "song=0", "--at", "song=8"]),
            &env,
        );

        for output in [&strip, &twice] {
            let Answer::Failed(failure) = output.answer() else {
                panic!("asked: {output:?}");
            };
            assert_eq!(failure.code, Code::BadArguments, "{failure:?}");
        }
        let Answer::Failed(failure) = strip.answer() else {
            unreachable!()
        };
        assert!(
            failure.message.contains("--look") && failure.message.contains("2 --at"),
            "{}",
            failure.message
        );
        assert!(!out.exists());
    }

    #[test]
    fn a_snapshot_the_canvas_refuses_is_printed_as_it_came_and_writes_no_file() {
        let dir = TestDir::new("snapshot-refused-by-canvas");
        let socket = dir.join("c.sock");
        let line = serde_json::to_string(&Answer::Failed(Failure::new(
            Code::NoSuchBoard,
            "this session has no board `plan`",
            "`canvas board list` lists the session's boards",
        )))
        .unwrap();
        let canvas = stand_in(&socket, &line);
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let out = dir.join("plan.png");

        let output = run(
            &args(&["snapshot", "plan", "--out", out.to_str().unwrap()]),
            &env,
        );

        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(
            sent["request"],
            json!({"command": "snapshot", "board": "plan"})
        );
        assert_eq!(output.line().unwrap(), line);
        assert!(!output.is_ok());
        assert!(!out.exists());
    }

    #[test]
    fn a_snapshot_command_line_that_makes_no_request_or_names_no_file_to_write_is_refused_before_any_call()
     {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("snapshot-refused");
        let env = Env::new(
            [
                ("CANVAS_SOCKET", dir.join("c.sock").into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );
        let out = dir.join("plan.png");
        let out = out.to_str().unwrap();
        let nowhere = dir.join("gone").join("plan.png");
        let directory = dir.to_str().unwrap();
        for (line, code, says) in [
            (&["snapshot", "plan"][..], Code::BadArguments, "needs --out"),
            (
                &["snapshot", "fig.png", "--out", out][..],
                Code::BadId,
                "the board `fig.png`",
            ),
            (
                &["snapshot", "plan", "--out", out, "--item", "a/b"][..],
                Code::BadId,
                "the item `a/b`",
            ),
            (
                &["snapshot", "plan", "--out", out, "--size", "big"][..],
                Code::BadArguments,
                "`big` is not a size",
            ),
            (
                &["snapshot", "plan", "--out", out, "--size", "15x800"][..],
                Code::BadContent,
                "15x800",
            ),
            (
                &["snapshot", "plan", "--out", out, "--size", "4097x800"][..],
                Code::BadContent,
                "4097x800",
            ),
            (
                &["snapshot", "plan", "--out", directory][..],
                Code::Io,
                "it is a directory",
            ),
            (
                &["snapshot", "plan", "--out", &format!("{out}/")][..],
                Code::Io,
                "it names a directory",
            ),
            (
                &["snapshot", "plan", "--out", nowhere.to_str().unwrap()][..],
                Code::Io,
                "its directory is not there",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        assert!(!dir.join("plan.png").exists());
    }

    /// The variables of a command line that talks to the canvas on `socket` for the session `s1`.
    fn session_env(socket: &std::path::Path) -> Env {
        Env::new(
            [
                ("CANVAS_SOCKET", socket.as_os_str().to_owned()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        )
    }

    #[test]
    fn state_get_sends_the_names_asked_for_or_none_and_prints_the_answer_as_it_came() {
        let dir = TestDir::new("state-get");
        let socket = dir.join("c.sock");
        let line =
            r#"{"ok": true, "result": {"board": "song", "state": {"bpm": 90, "key": "Am"}}}"#;
        let canvas = canvas_by_command(&socket, 2, move |_| line.to_owned());

        let named = run(
            &args(&["state", "get", "song", "bpm", "key"]),
            &session_env(&socket),
        );
        let all = run(&args(&["state", "get", "song"]), &session_env(&socket));

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "state_get", "board": "song", "names": ["bpm", "key"]
            }})
        );
        assert_eq!(
            calls[1]["request"],
            json!({"command": "state_get", "board": "song"})
        );
        assert_eq!(named.line().unwrap(), line);
        assert!(all.is_ok());
    }

    #[test]
    fn state_set_reads_each_word_as_the_type_of_its_name_which_it_asks_the_canvas_for_first() {
        let dir = TestDir::new("state-set-words");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 2, |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "state_get" => {
                    json!({"board": "song", "state": {"bpm": 90, "key": "Am", "playing": false, "swing": 0.5}})
                }
                "state_set" => json!({"board": "song", "changed": true}),
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });

        let output = run(
            &args(&[
                "state",
                "set",
                "song",
                "bpm=120",
                "key=A=minor, slowly",
                "playing=true",
                "swing=0.25",
            ]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert!(output.is_ok(), "{:?}", output.answer());
        assert_eq!(
            calls[0]["request"],
            json!({"command": "state_get", "board": "song", "names": ["bpm", "key", "playing", "swing"]})
        );
        assert_eq!(
            calls[1],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "state_set",
                "board": "song",
                "values": {"bpm": 120, "key": "A=minor, slowly", "playing": true, "swing": 0.25}
            }})
        );
    }

    #[test]
    fn a_word_that_does_not_read_as_its_names_type_is_refused_before_the_values_are_sent() {
        let dir = TestDir::new("state-set-typed");
        let socket = dir.join("c.sock");
        let lines = [
            &["bpm=fast"][..],
            &["bpm=inf"],
            &["bpm=1e400"],
            &["bpm= 90"],
            &["playing=yes"],
            &["playing=True"],
        ];
        // Each line asks for the types, and sends nothing after.
        let canvas = canvas_by_command(&socket, lines.len(), |call| {
            assert_eq!(call["request"]["command"], "state_get");
            json!({"ok": true, "result": {"board": "song", "state": {"bpm": 90, "playing": false}}})
                .to_string()
        });

        let refused: Vec<Failure> = lines
            .iter()
            .map(|words| {
                let mut line = vec!["state", "set", "song"];
                line.extend_from_slice(words);
                failure(&run(&args(&line), &session_env(&socket))).clone()
            })
            .collect();

        canvas.join().unwrap();
        for (failure, words) in refused.iter().zip(lines) {
            assert_eq!(failure.code, Code::BadArguments, "{words:?}");
        }
        assert_eq!(refused[0].message, "`bpm` is a number, and `fast` is not");
        assert!(
            refused[0].hint.contains("a number such as 120"),
            "{}",
            refused[0].hint
        );
        assert_eq!(
            refused[4].message,
            "`playing` is true or false, and `yes` is not"
        );
        assert!(
            refused[4].hint.starts_with("write true or false"),
            "{}",
            refused[4].hint
        );
    }

    #[test]
    fn state_set_from_a_file_or_stdin_sends_its_values_as_typed_in_one_call() {
        let dir = TestDir::new("state-set-file");
        let socket = dir.join("c.sock");
        let values = dir.join("values.json");
        std::fs::write(&values, r#"{"key": "C", "bpm": 120, "playing": true}"#).unwrap();
        let canvas = canvas_by_command(&socket, 2, |call| {
            assert_eq!(call["request"]["command"], "state_set");
            json!({"ok": true, "result": {"board": "song", "changed": true}}).to_string()
        });

        let from_file = run(
            &args(&["state", "set", "song", "--file", values.to_str().unwrap()]),
            &session_env(&socket),
        );
        let from_stdin = run(
            &args(&["state", "set", "song", "--stdin"]),
            &session_env(&socket).with_input(&b"{\"swing\": 0.5}"[..]),
        );

        let calls = canvas.join().unwrap();
        assert!(from_file.is_ok() && from_stdin.is_ok());
        assert_eq!(
            calls[0]["request"],
            json!({"command": "state_set", "board": "song", "values": {"bpm": 120, "key": "C", "playing": true}})
        );
        assert_eq!(calls[1]["request"]["values"], json!({"swing": 0.5}));
    }

    #[test]
    fn clock_sends_play_pause_toggle_or_seek_and_prints_the_answer_as_it_came() {
        let dir = TestDir::new("clock");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": true, "result": {"board": "song", "clock": "beat", "playing": true, "position": 4, "tempo": 90}}"#;
        let canvas = canvas_by_command(&socket, 5, move |_| line.to_owned());

        let outputs: Vec<Output> = [
            &["clock", "song", "beat", "play"][..],
            &["clock", "song", "beat", "pause"][..],
            &["clock", "song", "beat", "toggle"][..],
            &["clock", "song", "beat", "seek", "16.5"][..],
            &["clock", "song", "beat", "seek", "-4"][..],
        ]
        .iter()
        .map(|words| run(&args(words), &session_env(&socket)))
        .collect();

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "clock", "board": "song", "clock": "beat", "transport": "play"
            }})
        );
        assert_eq!(calls[1]["request"]["transport"], "pause");
        assert_eq!(calls[2]["request"]["transport"], "toggle");
        assert_eq!(
            calls[3]["request"],
            json!({"command": "clock", "board": "song", "clock": "beat", "seek": 16.5})
        );
        // A position before 0, a count-in, reads as the number it is, not as an option.
        assert_eq!(calls[4]["request"]["seek"], -4.0);
        assert_eq!(outputs[0].line().unwrap(), line);
        assert!(outputs.iter().all(Output::is_ok));
    }

    #[test]
    fn a_clock_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("clock-refused");
        let env = session_env(&dir.join("c.sock"));
        for (line, code, says) in [
            (
                &["clock", "song", "beat"][..],
                Code::BadArguments,
                "needs <what>",
            ),
            (
                &["clock", "song", "beat", "stop"][..],
                Code::BadArguments,
                "no clock command",
            ),
            (
                &["clock", "song", "beat", "seek"][..],
                Code::BadArguments,
                "one number of beats",
            ),
            (
                &["clock", "song", "beat", "seek", "x"][..],
                Code::BadArguments,
                "no number of beats",
            ),
            (
                &["clock", "song", "beat", "seek", "1e7"][..],
                Code::BadArguments,
                "no number of beats",
            ),
            (
                &["clock", "song", "beat", "seek", "inf"][..],
                Code::BadArguments,
                "no number of beats",
            ),
            (
                &["clock", "song", "beat", "play", "4"][..],
                Code::BadArguments,
                "takes nothing after it",
            ),
            (&["clock", "song", "a b", "play"][..], Code::BadId, "a b"),
        ] {
            let output = run(&args(line), &env);
            let Answer::Failed(failure) = output.answer() else {
                panic!("{line:?} was not refused");
            };
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        let no_session = run(&args(&["clock", "song", "beat", "play"]), &Env::default());
        let Answer::Failed(failure) = no_session.answer() else {
            panic!("a clock command without a session was not refused");
        };
        assert_eq!(failure.code, Code::SessionRequired);
    }

    #[test]
    fn a_state_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("state-refused");
        let env = session_env(&dir.join("c.sock"));
        let unread = dir.join("unread.json");
        std::fs::write(
            &unread,
            r#"{"bpm": null, "a b": 1, "key": "C", "key": "D"}"#,
        )
        .unwrap();
        let unread = unread.to_str().unwrap();
        for (line, code, says) in [
            (
                &["state", "set", "song"][..],
                Code::BadArguments,
                "needs the values",
            ),
            (
                &["state", "set", "song", "bpm=1", "--stdin"][..],
                Code::BadArguments,
                "takes one of",
            ),
            (
                &["state", "set", "song", "--file", "x", "--stdin"][..],
                Code::BadArguments,
                "takes one of",
            ),
            (
                &["state", "set", "song", "bpm"][..],
                Code::BadArguments,
                "`bpm` gives no value",
            ),
            (
                &["state", "set", "song", "a b=1"][..],
                Code::BadId,
                "the name `a b`",
            ),
            (
                &["state", "set", "song", "bpm=1", "bpm=2"][..],
                Code::BadArguments,
                "`bpm` is given twice",
            ),
            (
                &["state", "get", "song", "a.b"][..],
                Code::BadId,
                "the name `a.b`",
            ),
            (&["state", "get"][..], Code::BadArguments, "needs <board>"),
            (
                &["state", "set", "song", "--file", unread][..],
                Code::BadDocument,
                "the call has 3 problems",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        let output = run(&args(&["state", "set", "song", "--file", unread]), &env);
        let found: Vec<(&str, Code)> = failure(&output)
            .problems
            .iter()
            .map(|problem| (problem.at.as_str(), problem.code))
            .collect();
        assert_eq!(
            found,
            [
                ("values.bpm", Code::BadDocument),
                ("values", Code::BadId),
                ("values.key", Code::BadDocument)
            ]
        );
        // Without a session, nothing is read or asked.
        let sessionless = Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None);
        let output = run(&args(&["state", "set", "song", "bpm=1"]), &sessionless);
        assert_eq!(
            (failure(&output).code, failure(&output).message.as_str()),
            (
                Code::SessionRequired,
                "`state_set` needs a session, and the request names none"
            )
        );
    }

    #[test]
    fn events_sends_since_and_wait_for_the_session_and_prints_the_page_as_it_came() {
        let dir = TestDir::new("events");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": true, "result": {"events": [{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}], "next": 42, "dropped": 0}}"#;
        let canvas = canvas_by_command(&socket, 3, move |_| line.to_owned());

        let page = run(
            &args(&["events", "--since", "41", "--wait", "100"]),
            &session_env(&socket),
        );
        let bare = run(&args(&["events"]), &session_env(&socket));
        let longest = run(
            &args(&["events", "--wait=110", "--session", "s2"]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "events", "since": 41, "wait_secs": 100
            }})
        );
        assert_eq!(
            calls[1]["request"],
            json!({"command": "events", "since": 0, "wait_secs": 0}),
            "from the first event, without waiting"
        );
        assert_eq!(calls[2]["session"], "s2");
        assert_eq!(calls[2]["request"]["wait_secs"], 110);
        assert_eq!(page.line().unwrap(), line, "the page as it came");
        assert!(bare.is_ok() && longest.is_ok());
    }

    #[test]
    fn an_events_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("events-refused");
        let env = session_env(&dir.join("c.sock"));
        for (line, code, says) in [
            (
                &["events", "--wait", "111"][..],
                Code::BadArguments,
                "`--wait` is at most 110 seconds",
            ),
            (
                &["events", "--wait", "99999999999"][..],
                Code::BadArguments,
                "at most 110",
            ),
            (
                &["events", "--wait", "-1"][..],
                Code::BadArguments,
                "not `-1`",
            ),
            (
                &["events", "--wait", "1.5"][..],
                Code::BadArguments,
                "a number of seconds",
            ),
            (
                &["events", "--since", "+3"][..],
                Code::BadArguments,
                "`--since` is the number of the last event seen",
            ),
            (
                &["events", "--since", "1", "--since", "2"][..],
                Code::BadArguments,
                "given twice",
            ),
            (
                &["events", "41"][..],
                Code::BadArguments,
                "takes no arguments",
            ),
            (
                &["events", "--session", "a b"][..],
                Code::BadId,
                "the session `a b`",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        assert_eq!(
            failure(&run(&args(&["events", "--wait", "110"]), &env)).code,
            Code::NotRunning,
            "110 itself is sent"
        );
        let help = run(&args(&["events", "--help"]), &Env::default());
        let Answer::Done(help) = help.answer() else {
            panic!("no help");
        };
        let command = &help["commands"][0];
        assert_eq!(command["name"], "events");
        assert!(
            command["usage"]
                .as_str()
                .unwrap()
                .contains("[--wait <seconds>]"),
            "{command}"
        );
        assert!(
            command["does"].as_str().unwrap().contains("110 at most"),
            "{command}"
        );
    }

    #[test]
    fn events_sent_to_a_canvas_from_before_them_is_said_to_lack_the_request() {
        let dir = TestDir::new("events-older");
        let socket = dir.join("c.sock");
        let mut older = describe::description();
        older.build = "0.0.9".into();
        older.requests.retain(|command| command != "events");
        let said = described(&older);
        let canvas = canvas_by_command(&socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "describe" => said.clone(),
                _ => r#"{"ok": false, "error": {"code": "internal", "message": "this canvas build does not answer `events` yet: events arrive with milestone M2", "hint": "`canvas kinds` lists the requests this canvas answers"}}"#.to_owned(),
            }
        });

        let output = run(&args(&["events", "--wait", "5"]), &session_env(&socket));

        canvas.join().unwrap();
        let failure = failure(&output);
        assert_eq!(failure.code, Code::OlderCanvas);
        assert!(
            failure.message.contains("the request `events`"),
            "{}",
            failure.message
        );
    }

    /// The lines a watch printed to its output, each as it reads.
    fn printed(out: &[u8]) -> Vec<Value> {
        String::from_utf8(out.to_vec())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn watch_prints_the_answer_and_each_event_as_a_line_of_its_own_and_its_last_line_is_the_output()
    {
        let dir = TestDir::new("watch");
        let socket = dir.join("c.sock");
        let answer = r#"{"ok": true, "result": {"since": 41, "dropped": 0}}"#;
        let first = r#"{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}"#;
        let second = r#"{"seq": 43, "time": 1765400004.5, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "stop", "label": "Stop"}}"#;
        let behind = r#"{"ok": false, "error": {"code": "fell_behind", "message": "the watch fell behind", "hint": "watch again"}}"#;
        // The first watch ends with a last line; the second, with the canvas, with none.
        let canvas = canvas_by_command(&socket, 2, move |call| {
            if call["session"] == "s2" {
                [answer, first].join(
                    "
",
                )
            } else {
                [answer, first, second, behind].join(
                    "
",
                )
            }
        });

        let mut out = Vec::new();
        let ended = run_to(
            &args(&["watch", "--since", "41"]),
            &session_env(&socket),
            &mut out,
        );
        let mut out_of_second = Vec::new();
        let with_the_canvas = run_to(
            &args(&["watch", "--session", "s2"]),
            &session_env(&socket),
            &mut out_of_second,
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "watch", "since": 41}})
        );
        assert_eq!(
            calls[1]["request"],
            json!({"command": "watch", "since": 0}),
            "from the first event the canvas keeps"
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{answer}\n{first}\n{second}\n"),
            "each line as it came, the last one apart"
        );
        assert_eq!(ended.line().unwrap(), behind, "the last line as it came");
        assert!(!ended.is_ok());
        assert_eq!(failure(&ended).code, Code::FellBehind);
        assert_eq!(printed(&out_of_second).len(), 2);
        assert!(!with_the_canvas.is_ok());
        let ended = failure(&with_the_canvas);
        assert_eq!(ended.code, Code::NotRunning);
        assert!(
            ended.message.contains("the canvas ended") && ended.hint.contains("--since <seq>"),
            "{ended:?}"
        );
    }

    #[test]
    fn a_watch_the_canvas_refuses_prints_only_the_refusal_and_one_from_before_watch_says_what_it_lacks()
     {
        let dir = TestDir::new("watch-refused");
        let socket = dir.join("c.sock");
        let refusal = r#"{"ok": false, "error": {"code": "session_required", "message": "`watch` needs a session, and the request names none", "hint": "pass --session with a name for this agent session, or set CANVAS_SESSION"}}"#;
        let canvas = stand_in(&socket, refusal);
        let mut out = Vec::new();
        let refused = run_to(
            &args(&["watch"]),
            &Env::new([("CANVAS_SOCKET", socket.as_os_str().to_owned())], None),
            &mut out,
        );
        canvas.join().unwrap();

        let older_socket = dir.join("o.sock");
        let mut older = describe::description();
        older.build = "0.0.9".into();
        older.requests.retain(|command| command != "watch");
        let said = described(&older);
        let older_canvas = canvas_by_command(&older_socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "describe" => said.clone(),
                _ => r#"{"ok": false, "error": {"code": "bad_request", "message": "unknown variant `watch`", "hint": "check the call"}}"#.to_owned(),
            }
        });
        let mut out_of_older = Vec::new();
        let lacking = run_to(
            &args(&["watch"]),
            &session_env(&older_socket),
            &mut out_of_older,
        );
        older_canvas.join().unwrap();

        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
        assert_eq!(refused.line().unwrap(), refusal);
        let lacks = failure(&lacking);
        assert_eq!(lacks.code, Code::OlderCanvas);
        assert!(
            lacks.message.contains("the request `watch`"),
            "{}",
            lacks.message
        );
        assert!(out_of_older.is_empty());
    }

    #[test]
    fn a_watch_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("watch-args");
        let env = session_env(&dir.join("c.sock"));
        for (line, code, says) in [
            (
                &["watch", "--since", "+3"][..],
                Code::BadArguments,
                "`--since` is the number of the last event seen",
            ),
            (
                &["watch", "--since", "-1"][..],
                Code::BadArguments,
                "not `-1`",
            ),
            (
                &["watch", "--since", "1", "--since", "2"][..],
                Code::BadArguments,
                "given twice",
            ),
            (
                &["watch", "41"][..],
                Code::BadArguments,
                "takes no arguments",
            ),
            (&["watch", "--wait", "5"][..], Code::BadArguments, "--wait"),
            (
                &["watch", "--session", "a b"][..],
                Code::BadId,
                "the session `a b`",
            ),
        ] {
            let mut out = Vec::new();
            let output = run_to(&args(line), &env, &mut out);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
            assert!(out.is_empty(), "{line:?}");
        }
        assert_eq!(
            failure(&run(&args(&["watch", "--since", "7"]), &env)).code,
            Code::NotRunning
        );
        let help = run(&args(&["watch", "--help"]), &Env::default());
        let Answer::Done(help) = help.answer() else {
            panic!("no help");
        };
        let command = &help["commands"][0];
        assert_eq!(command["name"], "watch");
        assert_eq!(
            command["usage"],
            "canvas watch [--since <n>] [--session <session>]"
        );
        let does = command["does"].as_str().unwrap();
        for says in [
            "`fell_behind`",
            "`not_running`",
            "1,000",
            "canvas events --wait",
        ] {
            assert!(does.contains(says), "{says}: {does}");
        }
    }

    #[test]
    fn a_canvas_from_before_board_state_is_said_to_lack_its_requests() {
        let dir = TestDir::new("state-older");
        let socket = dir.join("c.sock");
        let mut older = describe::description();
        older.build = "0.0.9".into();
        older
            .requests
            .retain(|command| !command.starts_with("state_"));
        let older = described(&older);
        let canvas = canvas_by_command(&socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "describe" => older.clone(),
                _ => r#"{"ok": false, "error": {"code": "bad_request", "message": "the canvas could not read the request: unknown variant `state_get`", "hint": "h"}}"#.to_owned(),
            }
        });

        let output = run(
            &args(&["state", "set", "song", "bpm=120"]),
            &session_env(&socket),
        );

        canvas.join().unwrap();
        let older = failure(&output);
        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older.message.contains("the request `state_get`"),
            "{}",
            older.message
        );
    }

    #[test]
    fn board_apply_sends_the_documents_state_and_asks_for_it_to_start_again_with_reset_state() {
        let dir = TestDir::new("board-apply-state");
        let socket = dir.join("c.sock");
        let document = dir.join("song.json");
        std::fs::write(
            &document,
            r#"{"title": "Song", "state": {"bpm": 90, "key": "Am"}}"#,
        )
        .unwrap();
        let canvas = canvas_by_command(&socket, 2, |_| {
            json!({"ok": true, "result": {"board": "song", "revision": 1, "created": false, "changed": false}})
                .to_string()
        });
        let apply = |more: &[&str]| {
            let mut line = vec![
                "board",
                "apply",
                "song",
                "--file",
                document.to_str().unwrap(),
            ];
            line.extend_from_slice(more);
            run(&args(&line), &session_env(&socket))
        };

        let kept = apply(&[]);
        let reset = apply(&["--reset-state"]);

        let calls = canvas.join().unwrap();
        assert!(kept.is_ok() && reset.is_ok());
        assert_eq!(
            calls[0]["request"],
            json!({"command": "board_apply", "board": "song", "title": "Song", "state": {"bpm": 90, "key": "Am"}})
        );
        assert_eq!(calls[1]["request"]["reset_state"], true);
        assert_eq!(calls[1]["request"]["state"], calls[0]["request"]["state"]);
    }

    #[test]
    fn note_add_sends_the_text_as_written_from_a_file_or_stdin_with_its_place_and_prints_the_answer_as_it_came()
     {
        let dir = TestDir::new("note-add");
        let socket = dir.join("c.sock");
        let file = dir.join("note.txt");
        std::fs::write(&file, "Less shine here,\nby the rim.\n").unwrap();
        let file = file.to_str().unwrap();
        let line = r#"{"ok": true, "result": {"board": "review", "note": 2}}"#;
        let canvas = canvas_by_command(&socket, 5, move |_| line.to_owned());

        let at = run(
            &args(&[
                "note", "add", "review", "--item", "after", "--point", "240,160", "--file", file,
            ]),
            &session_env(&socket),
        );
        let answer = run(
            &args(&["note", "add", "review", "--to", "1", "--stdin"]),
            &session_env(&socket).with_input(&b"Toned down."[..]),
        );
        let on_board = run(
            &args(&["note", "add", "review", "--file", file, "--session", "s2"]),
            &session_env(&socket),
        );
        let on_a_node = run(
            &args(&[
                "note",
                "add",
                "review",
                "--item",
                "chair",
                "--at",
                "0.25,1,-5e-1",
                "--node",
                "seat",
                "--stdin",
            ]),
            &session_env(&socket).with_input(&b"A tear."[..]),
        );
        let in_the_scene = run(
            &args(&[
                "note",
                "add",
                "review",
                "--item",
                "chair",
                "--at",
                "1.5, 0, 2",
                "--stdin",
            ]),
            &session_env(&socket).with_input(&b"Here."[..]),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "note_add", "board": "review", "text": "Less shine here,\nby the rim.\n",
                "item": "after", "point": [240, 160]
            }})
        );
        assert_eq!(
            calls[1]["request"],
            json!({"command": "note_add", "board": "review", "text": "Toned down.", "to": 1})
        );
        assert_eq!(calls[2]["session"], "s2");
        assert_eq!(
            calls[2]["request"],
            json!({"command": "note_add", "board": "review", "text": "Less shine here,\nby the rim.\n"})
        );
        assert_eq!(
            calls[3]["request"],
            json!({"command": "note_add", "board": "review", "text": "A tear.", "item": "chair",
                   "at": [0.25, 1.0, -0.5], "node": "seat"})
        );
        assert_eq!(
            calls[4]["request"],
            json!({"command": "note_add", "board": "review", "text": "Here.", "item": "chair",
                   "at": [1.5, 0.0, 2.0]})
        );
        for output in [&at, &answer, &on_board, &on_a_node, &in_the_scene] {
            assert_eq!(output.line().unwrap(), line);
        }
    }

    #[test]
    fn note_list_and_note_remove_send_their_requests_and_print_the_answer_as_it_came() {
        let dir = TestDir::new("note-list");
        let socket = dir.join("c.sock");
        let listed = r#"{"ok": true, "result": {"board": "review", "notes": [{"note": 1, "by": "person", "time": 1765400000.125, "item": "after", "point": [240, 160], "text": "Less shine here."}]}}"#;
        let removed = r#"{"ok": true, "result": {"board": "review", "note": 2, "removed": true}}"#;
        let canvas = canvas_by_command(&socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "note_list" => listed.to_owned(),
                _ => removed.to_owned(),
            }
        });

        let list = run(&args(&["note", "list", "review"]), &session_env(&socket));
        let remove = run(
            &args(&["note", "remove", "review", "2"]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "note_list", "board": "review"}})
        );
        assert_eq!(
            calls[1]["request"],
            json!({"command": "note_remove", "board": "review", "note": 2})
        );
        assert_eq!(list.line().unwrap(), listed);
        assert_eq!(remove.line().unwrap(), removed);

        let help = run(&args(&["help", "note"]), &Env::default());
        let Answer::Done(help) = help.answer() else {
            panic!("no help");
        };
        let names: Vec<&str> = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["note add", "note list", "note remove"]);
        assert_eq!(
            help["commands"][0]["usage"],
            "canvas note add <board> [--item <item> [--point <x>,<y> | --at <x>,<y>,<z> [--node <id>]]] [--to <n>] \
             (--file <path> | --stdin) [--session <session>]"
        );
        let group = run(&args(&["note"]), &Env::default());
        assert!(
            failure(&group)
                .message
                .contains("`note` needs one of: add, list, remove"),
            "{}",
            failure(&group).message
        );
    }

    #[test]
    fn a_note_command_line_that_makes_no_request_is_refused_before_any_call_in_the_canvass_order() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("note-args");
        let env = session_env(&dir.join("c.sock"));
        let blank = dir.join("blank.txt");
        std::fs::write(&blank, " \n\t\n").unwrap();
        let long = dir.join("long.txt");
        std::fs::write(&long, "a".repeat(4_097)).unwrap();
        let huge = dir.join("huge.txt");
        std::fs::write(&huge, vec![b'a'; MAX_SMALL_LINE_BYTES + 1]).unwrap();
        let latin = dir.join("latin.txt");
        std::fs::write(&latin, b"caf\xe9").unwrap();
        let [blank, long, huge, latin] =
            [&blank, &long, &huge, &latin].map(|path| path.to_str().unwrap());
        for (line, code, says) in [
            (
                &["note", "add", "review"][..],
                Code::BadArguments,
                "`note add` needs its content: --file <path>, or --stdin",
            ),
            (
                &["note", "add", "review", "--file", blank, "--stdin"][..],
                Code::BadArguments,
                "takes one of --file and --stdin",
            ),
            (
                &["note", "add", "review", "--text", "Hi", "--stdin"][..],
                Code::BadArguments,
                "has no option `--text`",
            ),
            (
                &["note", "add", "review", "--hash", "4a7d", "--stdin"][..],
                Code::BadArguments,
                "has no option `--hash`",
            ),
            (
                &["note", "add", "a/b", "--stdin"][..],
                Code::BadId,
                "the board `a/b`",
            ),
            (
                &["note", "add", "review", "--item", "a b", "--stdin"][..],
                Code::BadId,
                "the item `a b`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "after", "--point", "240", "--stdin",
                ][..],
                Code::BadArguments,
                "`--point` is a pixel",
            ),
            (
                &[
                    "note", "add", "review", "--item", "after", "--point", "240,-1", "--stdin",
                ][..],
                Code::BadArguments,
                "not `240,-1`",
            ),
            (
                &[
                    "note",
                    "add",
                    "review",
                    "--item",
                    "after",
                    "--point",
                    "4294967296,0",
                    "--stdin",
                ][..],
                Code::BadArguments,
                "`--point`",
            ),
            (
                &["note", "add", "review", "--to", "+1", "--stdin"][..],
                Code::BadArguments,
                "`--to` is the number of the note",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,2", "--stdin",
                ][..],
                Code::BadArguments,
                "`--at` is a point of the scene, x,y,z",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,2,3,4", "--stdin",
                ][..],
                Code::BadArguments,
                "not `1,2,3,4`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,inf,3", "--stdin",
                ][..],
                Code::BadArguments,
                "not `1,inf,3`",
            ),
            // Past what a scene's numbers may be, which no pin could show.
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,1e39,3", "--stdin",
                ][..],
                Code::BadArguments,
                "and a point of a scene is at most 1,000,000 in magnitude",
            ),
            (
                &[
                    "note",
                    "add",
                    "review",
                    "--item",
                    "chair",
                    "--at",
                    "0,0,-1000000.5",
                    "--stdin",
                ][..],
                Code::BadArguments,
                "`--at` holds -1000000.5",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,2,3", "--node", "a b",
                    "--stdin",
                ][..],
                Code::BadId,
                "the node `a b`",
            ),
            (
                &["note", "add", "review", "--file", huge][..],
                Code::TooLarge,
                "more than the 4096 bytes",
            ),
            (
                &["note", "add", "review", "--file", latin][..],
                Code::BadContent,
                "is not UTF-8",
            ),
            // The canvas's own order: the text, blank then too long, then its place.
            (
                &[
                    "note", "add", "review", "--point", "1,2", "--to", "1", "--file", blank,
                ][..],
                Code::BadContent,
                "a note's text is blank",
            ),
            (
                &["note", "add", "review", "--point", "1,2", "--file", long][..],
                Code::TooLarge,
                "holds 4097 bytes, past the cap of 4096",
            ),
            (
                &["note", "add", "review", "--point", "240,160", "--stdin"][..],
                Code::BadRequest,
                "names no `item`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "after", "--to", "1", "--stdin",
                ][..],
                Code::BadRequest,
                "answers note 1",
            ),
            // A scene's point, checked before the call as the canvas checks it.
            (
                &["note", "add", "review", "--at", "1,2,3", "--stdin"][..],
                Code::BadRequest,
                "`at` is a point of a scene item, and the note names no `item`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--node", "seat", "--stdin",
                ][..],
                Code::BadRequest,
                "the note gives no `at`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--point", "1,2", "--at", "1,2,3",
                    "--stdin",
                ][..],
                Code::BadRequest,
                "both `point`",
            ),
            (
                &[
                    "note", "add", "review", "--item", "chair", "--at", "1,2,3", "--to", "1",
                    "--stdin",
                ][..],
                Code::BadRequest,
                "gives no `item`, `point` or `at`",
            ),
            (
                &["note", "list", "review", "3"][..],
                Code::BadArguments,
                "was given `3` as well",
            ),
            (
                &["note", "remove", "review"][..],
                Code::BadArguments,
                "`note remove` needs <n>",
            ),
            (
                &["note", "remove", "review", "+2"][..],
                Code::BadArguments,
                "`<n>` is the number of a note",
            ),
            (
                &["note", "remove", "review", "two"][..],
                Code::BadArguments,
                "not `two`",
            ),
            (
                &["note", "remove", "review", "-2"][..],
                Code::BadArguments,
                "not `-2`",
            ),
            (
                &["note", "remove", "review", "2", "--session", "a b"][..],
                Code::BadId,
                "the session `a b`",
            ),
        ] {
            let output = run(
                &args(line),
                &env.clone().with_input(&b"Less shine here."[..]),
            );
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        let unnamed = run(
            &args(&["note", "add", "review", "--stdin"]),
            &Env::new(
                [("CANVAS_SOCKET", dir.join("c.sock").into_os_string())],
                None,
            ),
        );
        assert_eq!(failure(&unnamed).code, Code::SessionRequired);
        for line in [
            &[
                "note", "add", "review", "--item", "after", "--point", "240,160", "--stdin",
            ][..],
            &["note", "add", "review", "--to", "1", "--stdin"],
            &["note", "list", "review"],
            &["note", "remove", "review", "2"],
        ] {
            let output = run(
                &args(line),
                &env.clone().with_input(&b"Less shine here."[..]),
            );
            assert_eq!(failure(&output).code, Code::NotRunning, "{line:?}");
        }
    }

    #[test]
    fn note_commands_sent_to_a_canvas_from_before_notes_are_said_to_lack_their_request() {
        let dir = TestDir::new("note-older");
        let socket = dir.join("c.sock");
        let mut older = describe::description();
        older.build = "0.0.9".into();
        older
            .requests
            .retain(|command| !command.starts_with("note_"));
        let said = described(&older);
        let canvas = canvas_by_command(&socket, 6, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "describe" => said.clone(),
                command => json!({"ok": false, "error": {
                    "code": "bad_request",
                    "message": format!("the canvas could not read the request: unknown variant `{command}`"),
                    "hint": "h"
                }})
                .to_string(),
            }
        });

        let outputs = [
            run(
                &args(&["note", "add", "review", "--stdin"]),
                &session_env(&socket).with_input(&b"Less shine here."[..]),
            ),
            run(&args(&["note", "list", "review"]), &session_env(&socket)),
            run(
                &args(&["note", "remove", "review", "2"]),
                &session_env(&socket),
            ),
        ];

        canvas.join().unwrap();
        for (output, command) in outputs.iter().zip(["note_add", "note_list", "note_remove"]) {
            let older = failure(output);
            assert_eq!(older.code, Code::OlderCanvas, "{command}: {older:?}");
            assert!(
                older.message.contains(&format!("the request `{command}`"))
                    && older.message.contains("build 0.0.9")
                    && older
                        .message
                        .ends_with(&format!("unknown variant `{command}`")),
                "{}",
                older.message
            );
        }
    }

    /// The answer of a canvas whose board `talk` holds the items `items`, each an id and its kind, as `board_get`
    /// gives them.
    fn talk_board(items: &[(&str, &str)]) -> String {
        let items: Vec<Value> = items
            .iter()
            .map(|(id, kind)| json!({"id": id, "content": {"kind": kind}}))
            .collect();
        json!({"ok": true, "result": {"board": "talk", "session": "s1", "title": "Chat", "revision": 1,
            "layout": null, "items": items}})
        .to_string()
    }

    #[test]
    fn say_sends_text_or_spans_from_a_file_or_stdin_to_the_feed_named_or_the_boards_only_one() {
        let dir = TestDir::new("say");
        let socket = dir.join("c.sock");
        let file = dir.join("line.txt");
        std::fs::write(&file, "Done: the plot is up.\r\n").unwrap();
        let spans = dir.join("spans.json");
        std::fs::write(
            &spans,
            r#"[{"text": "Done", "strong": true}, {"text": " - see the plot."}]"#,
        )
        .unwrap();
        let [file, spans] = [&file, &spans].map(|path| path.to_str().unwrap());
        let said = r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 4}}"#;
        let board = talk_board(&[("intro", "text"), ("chat", "feed"), ("go", "button")]);
        let canvas = canvas_by_command(&socket, 5, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "board_get" => board.clone(),
                _ => said.to_owned(),
            }
        });

        let only = run(
            &args(&["say", "talk", "--file", file]),
            &session_env(&socket),
        );
        let from_stdin = run(
            &args(&["say", "talk", "--item", "chat", "--stdin"]),
            &session_env(&socket).with_input(&b"Two lines,\nkept.\n\n"[..]),
        );
        let styled = run(
            &args(&["say", "talk", "--item", "chat", "--file", spans, "--spans"]),
            &session_env(&socket),
        );
        let styled_stdin = run(
            &args(&[
                "say",
                "talk",
                "--item",
                "side",
                "--stdin",
                "--spans",
                "--session",
                "s2",
            ]),
            &session_env(&socket).with_input(&br#"[{"text": "Hi", "color": "teal"}]"#[..]),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {"command": "board_get", "board": "talk"}})
        );
        assert_eq!(
            calls[1],
            json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": {
                "command": "say", "board": "talk", "item": "chat", "spans": [{"text": "Done: the plot is up."}]
            }})
        );
        // One line end goes, and no more: the words are sent as written.
        assert_eq!(
            calls[2]["request"]["spans"],
            json!([{"text": "Two lines,\nkept.\n"}])
        );
        assert_eq!(
            calls[3]["request"],
            json!({"command": "say", "board": "talk", "item": "chat", "spans": [
                {"text": "Done", "strong": true}, {"text": " - see the plot."}
            ]})
        );
        assert_eq!(calls[4]["session"], "s2");
        assert_eq!(
            calls[4]["request"],
            json!({"command": "say", "board": "talk", "item": "side", "spans": [{"text": "Hi", "color": "teal"}]})
        );
        for output in [&only, &from_stdin, &styled, &styled_stdin] {
            assert_eq!(output.line().unwrap(), said);
        }
    }

    #[test]
    fn say_without_item_needs_a_board_of_one_feed_and_names_its_feeds_and_the_canvass_refusal_stands()
     {
        let dir = TestDir::new("say-feeds");
        let socket = dir.join("c.sock");
        let none = talk_board(&[("intro", "text")]);
        let two = talk_board(&[("chat", "feed"), ("intro", "text"), ("log", "feed")]);
        let missing = r#"{"ok": false, "error": {"code": "no_such_board", "message": "session `s1` has no board `talk`", "hint": "h"}}"#;
        let answers = [none, two, missing.to_owned()];
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let canvas = canvas_by_command(&socket, 3, move |_| {
            answers[asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst)].clone()
        });
        let env = session_env(&socket);

        let no_feed = run(
            &args(&["say", "talk", "--stdin"]),
            &env.clone().with_input(&b"Hi"[..]),
        );
        let several = run(
            &args(&["say", "talk", "--stdin"]),
            &env.clone().with_input(&b"Hi"[..]),
        );
        let no_board = run(
            &args(&["say", "talk", "--stdin"]),
            &env.clone().with_input(&b"Hi"[..]),
        );

        let calls = canvas.join().unwrap();
        assert!(
            calls
                .iter()
                .all(|call| call["request"]["command"] == "board_get"),
            "{calls:?}"
        );
        let no_feed = failure(&no_feed);
        assert_eq!(no_feed.code, Code::BadArguments);
        assert!(
            no_feed.message.contains("has no feed"),
            "{}",
            no_feed.message
        );
        assert!(
            no_feed.hint.contains("canvas chat talk"),
            "{}",
            no_feed.hint
        );
        let several = failure(&several);
        assert_eq!(several.code, Code::BadArguments);
        assert!(
            several.message.contains("has 2 feeds, `chat`, `log`"),
            "{}",
            several.message
        );
        assert!(several.hint.contains("--item chat"), "{}", several.hint);
        assert_eq!(no_board.line().unwrap(), missing);
    }

    #[test]
    fn a_say_command_line_that_makes_no_line_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("say-args");
        let env = session_env(&dir.join("c.sock"));
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let blank = file("blank.txt", b" \n\t\n");
        let long = file("long.txt", &vec![b'a'; MAX_SAY_BYTES + 1]);
        let huge = file("huge.txt", &vec![b'a'; MAX_SMALL_LINE_BYTES + 1]);
        let latin = file("latin.txt", b"caf\xe9");
        let link = file(
            "link.json",
            br#"[{"text": "See"}, {"text": "this", "link": "open"}]"#,
        );
        let none = file("none.json", b"[]");
        let not_json = file("not.json", b"Hi there");
        let colour = file("colour.json", br#"[{"text": "Hi", "color": "plaid"}]"#);
        for (line, code, says) in [
            (
                &["say", "talk"][..],
                Code::BadArguments,
                "`say` needs its content: --file <path>, or --stdin",
            ),
            (
                &["say", "talk", "--file", &blank, "--stdin"][..],
                Code::BadArguments,
                "takes one of --file and --stdin",
            ),
            (
                &["say", "talk", "Hi"][..],
                Code::BadArguments,
                "was given `Hi` as well",
            ),
            (
                &["say", "talk", "--hash", "4a7d", "--stdin"][..],
                Code::BadArguments,
                "has no option `--hash`",
            ),
            (
                &["say", "a/b", "--stdin"][..],
                Code::BadId,
                "the board `a/b`",
            ),
            (
                &["say", "talk", "--item", "a b", "--stdin"][..],
                Code::BadId,
                "the item `a b`",
            ),
            (
                &["say", "talk", "--wait", "0", "--stdin"][..],
                Code::BadArguments,
                "from 1 to 110",
            ),
            (
                &["say", "talk", "--wait", "111", "--stdin"][..],
                Code::BadArguments,
                "not `111`",
            ),
            (
                &["say", "talk", "--wait", "1.5", "--stdin"][..],
                Code::BadArguments,
                "not `1.5`",
            ),
            (
                &["say", "talk", "--wait", "+5", "--stdin"][..],
                Code::BadArguments,
                "not `+5`",
            ),
            (
                &["say", "talk", "--wait", "99999999999", "--stdin"][..],
                Code::BadArguments,
                "not `99999999999`",
            ),
            (
                &["say", "talk", "--file", &huge][..],
                Code::TooLarge,
                "more than a line can",
            ),
            (
                &["say", "talk", "--file", &latin][..],
                Code::BadContent,
                "is not UTF-8",
            ),
            (
                &["say", "talk", "--file", &not_json, "--spans"][..],
                Code::BadContent,
                "do not read as a JSON array",
            ),
            // The canvas's own order for a line's shape.
            (
                &["say", "talk", "--file", &none, "--spans"][..],
                Code::BadContent,
                "carries no spans",
            ),
            (
                &["say", "talk", "--file", &long][..],
                Code::TooLarge,
                "16385 bytes of words",
            ),
            (
                &["say", "talk", "--file", &blank][..],
                Code::BadContent,
                "its spans are blank",
            ),
            (
                &["say", "talk", "--file", &link, "--spans"][..],
                Code::BadContent,
                "`spans[1].link`",
            ),
            (
                &["say", "talk", "--file", &colour, "--spans"][..],
                Code::BadContent,
                "plaid",
            ),
        ] {
            let output = run(&args(line), &env.clone().with_input(&b"Hi"[..]));
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        let unnamed = run(
            &args(&["say", "talk", "--file", &latin]),
            &Env::new(
                [("CANVAS_SOCKET", dir.join("c.sock").into_os_string())],
                None,
            ),
        );
        assert_eq!(
            failure(&unnamed).code,
            Code::SessionRequired,
            "the session is checked before the words are read"
        );
        for line in [
            &["say", "talk", "--stdin"][..],
            &["say", "talk", "--item", "chat", "--stdin", "--wait", "5"],
        ] {
            let output = run(&args(line), &env.clone().with_input(&b"Hi"[..]));
            assert_eq!(failure(&output).code, Code::NotRunning, "{line:?}");
        }
    }

    /// A `chat` event of board `talk` as `canvas events` prints it: number `seq`, by `by`, in the feed `item`, its
    /// entry `entry` and its `text`.
    fn chat_event(seq: u64, by: &str, item: &str, entry: u64, text: &str) -> Value {
        json!({"seq": seq, "time": 1_765_400_000.5, "session": "s1", "board": "talk", "by": by, "kind": "chat",
            "payload": {"item": item, "entry": entry, "text": text}})
    }

    #[test]
    fn say_wait_reads_from_where_the_canvas_says_the_log_stood_and_adds_the_persons_next_line_in_that_feed_as_reply()
     {
        let dir = TestDir::new("say-wait");
        let socket = dir.join("c.sock");
        let said =
            r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 5, "since": 41}}"#;
        let mut other_board = chat_event(44, "person", "chat", 9, "Elsewhere.");
        other_board["board"] = json!("other");
        let page = json!({"ok": true, "result": {"events": [
            chat_event(42, "person", "chat", 4, "Sent before the line."),
            chat_event(43, "person", "side", 6, "Another feed."),
            other_board,
            chat_event(45, "agent", "chat", 7, "Not a reply."),
            chat_event(46, "person", "chat", 8, "   "),
            {"seq": 47, "time": 1_765_400_001.0, "session": "s1", "board": "talk", "by": "person", "kind": "press",
             "payload": {"item": "go", "label": "Go"}},
            chat_event(48, "stand_in", "chat", 9, "Yes, go on."),
            chat_event(49, "person", "chat", 10, "And more."),
        ], "next": 49}})
        .to_string();
        let canvas = canvas_by_command(&socket, 3, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "say" => said.to_owned(),
                _ if call["request"]["until"] == 48 => json!({"ok": true, "result": {"events": [
                    chat_event(48, "stand_in", "chat", 9, "Yes, go on."),
                ], "next": 48}})
                .to_string(),
                _ => page.clone(),
            }
        });

        let output = run(
            &args(&["say", "talk", "--item", "chat", "--stdin", "--wait", "20"]),
            &session_env(&socket).with_input(&b"Shall I go on?"[..]),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(calls[0]["request"]["command"], "say", "no reading before");
        assert_eq!(calls[1]["request"]["command"], "events");
        assert_eq!(
            calls[1]["request"]["since"], 41,
            "from where the log stood as the line was made"
        );
        assert!(
            calls[1]["request"]["wait_secs"].as_u64().unwrap() >= 19,
            "{}",
            calls[1]
        );
        assert_eq!(calls[1]["request"]["peek"], true, "read past, left unread");
        assert_eq!(
            calls[2]["request"],
            json!({"command": "events", "since": 47, "wait_secs": 0, "until": 48}),
            "the reply read once more, alone, and given"
        );
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(
            (&result["entry"], &result["since"]),
            (&json!(5), &json!(41))
        );
        assert_eq!(
            result["reply"],
            chat_event(48, "stand_in", "chat", 9, "Yes, go on.")
        );
    }

    #[test]
    fn say_wait_from_a_canvas_that_answers_no_since_reads_nothing_and_says_so() {
        let dir = TestDir::new("say-wait-no-since");
        let socket = dir.join("c.sock");
        let said = r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 1}}"#;
        let canvas = canvas_by_command(&socket, 1, move |_| said.to_owned());

        let output = run(
            &args(&["say", "talk", "--item", "chat", "--stdin", "--wait", "5"]),
            &session_env(&socket).with_input(&b"Anyone?"[..]),
        );

        assert_eq!(canvas.join().unwrap().len(), 1, "only the `say`");
        let Answer::Failed(failure) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(failure.code, Code::Internal);
        assert!(failure.message.contains("no `since`"), "{failure:?}");
    }

    #[test]
    fn wait_reads_on_from_what_the_agent_was_given_and_prints_the_first_event_it_wants_alone() {
        let dir = TestDir::new("wait-person");
        let socket = dir.join("c.sock");
        let mut by_clock = event(6, "plan", "send", json!({"what": "beat", "values": {}}));
        by_clock["by"] = json!("clock");
        let elsewhere = event(7, "other", "press", json!({"item": "go", "label": "Go"}));
        let wanted = event(8, "plan", "press", json!({"item": "go", "label": "Go"}));
        let page =
            json!({"ok": true, "result": {"events": [by_clock, elsewhere, wanted], "next": 8}});
        let alone = json!({"ok": true, "result": {"events": [wanted], "next": 8}});
        let canvas = canvas_by_command(&socket, 3, move |call| {
            if call["request"]["command"] == "status" {
                return json!({"ok": true, "result": {"app": "0.1.0", "protocol": PROTOCOL_VERSION,
                    "listening": [{"session": "s1", "watches": 0, "waiting": 0, "read": 5, "newest": 9,
                                   "looked": null}]}})
                .to_string();
            }
            if call["request"]["peek"] == true {
                page.to_string()
            } else {
                alone.to_string()
            }
        });

        let output = run(
            &args(&["wait", "--board", "plan", "--by", "person"]),
            &session_env(&socket),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[1]["request"],
            json!({"command": "events", "since": 5, "wait_secs": MAX_WAIT_SECS, "peek": true}),
            "from the newest event the agent was given, each call waiting as long as one may"
        );
        assert_eq!(
            calls[2]["request"],
            json!({"command": "events", "since": 7, "wait_secs": 0, "until": 8}),
            "the event printed is given to the agent, and those read past are not"
        );
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(
            result,
            &json!({"events": [event(8, "plan", "press", json!({"item": "go", "label": "Go"}))],
                                   "next": 8})
        );
    }

    #[test]
    fn wait_refuses_a_by_or_a_for_it_cannot_read_before_any_call() {
        for (line, says) in [
            (
                &["wait", "--by", "someone"][..],
                "one of person, stand_in, agent, clock",
            ),
            (
                &["wait", "--for", "0"][..],
                "`--for` is a number of seconds",
            ),
            (
                &["wait", "--for", "ten"][..],
                "`--for` is a number of seconds",
            ),
            (&["wait", "--since", "-1"][..], "`--since` is the number"),
        ] {
            let output = run(&args(line), &Env::default());
            let Answer::Failed(failure) = output.answer() else {
                panic!("{line:?} was not refused");
            };
            assert_eq!(failure.code, Code::BadArguments, "{line:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn say_wait_adds_null_when_no_reply_comes_in_time() {
        let dir = TestDir::new("say-wait-none");
        let socket = dir.join("c.sock");
        let said =
            r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 1, "since": 3}}"#;
        let quiet = r#"{"ok": true, "result": {"events": [], "next": 3}}"#;
        let canvas = canvas_by_command(&socket, 3, move |call| {
            if call["request"]["command"] == "say" {
                return said.to_owned();
            }
            assert_eq!(call["request"]["peek"], true, "{call}");
            if call["request"]["wait_secs"].as_u64().unwrap() > 0 {
                // The canvas waits the whole time, and nothing comes.
                std::thread::sleep(Duration::from_millis(1_100));
            }
            quiet.to_owned()
        });

        let output = run(
            &args(&["say", "talk", "--item", "chat", "--stdin", "--wait", "1"]),
            &session_env(&socket).with_input(&b"Anyone?"[..]),
        );

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[2]["request"],
            json!({"command": "events", "since": 3, "wait_secs": 0, "peek": true})
        );
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(
            result,
            &json!({"board": "talk", "item": "chat", "entry": 1, "since": 3, "reply": null, "next": 3}),
            "`next`: where to read on from, past the pages read"
        );
    }

    #[test]
    fn say_wait_on_a_canvas_from_before_peek_reads_as_before_and_one_whose_last_read_fails_still_prints_the_reply()
     {
        let dir = TestDir::new("say-wait-older");
        let socket = dir.join("c.sock");
        let said =
            r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 1, "since": 3}}"#;
        let page = json!({"ok": true, "result": {"events": [
            chat_event(4, "person", "chat", 2, "Yes."),
        ], "next": 4}})
        .to_string();
        // A canvas that cannot read `peek`, of this build as far as it says; its description is not asked for, as it
        // describes itself as this build.
        let describe =
            json!({"ok": true, "result": symbios_canvas_protocol::describe::description()})
                .to_string();
        let older = canvas_by_command(&socket, 4, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "say" => said.to_owned(),
                "describe" => describe.clone(),
                _ if call["request"]["peek"] == true => json!({"ok": false, "error": {"code": "bad_request",
                    "message": "unknown field `peek`, expected `since` or `wait_secs`", "hint": "h"}})
                .to_string(),
                _ => page.clone(),
            }
        });

        let output = run(
            &args(&["say", "talk", "--item", "chat", "--stdin", "--wait", "5"]),
            &session_env(&socket).with_input(&b"Go on?"[..]),
        );

        let calls = older.join().unwrap();
        let events: Vec<&Value> = calls
            .iter()
            .map(|call| &call["request"])
            .filter(|request| request["command"] == "events")
            .collect();
        assert_eq!(
            events,
            [
                &json!({"command": "events", "since": 3, "wait_secs": 5, "peek": true}),
                &json!({"command": "events", "since": 3, "wait_secs": 5})
            ],
            "read again without a peek, and not once more"
        );
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(result["reply"], chat_event(4, "person", "chat", 2, "Yes."));

        // A canvas that ends before the reply is read on its own: the reply is printed all the same.
        std::fs::remove_file(&socket).unwrap();
        let said =
            r#"{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 1, "since": 3}}"#;
        let page = json!({"ok": true, "result": {"events": [
            chat_event(4, "person", "chat", 2, "Yes."),
        ], "next": 4}})
        .to_string();
        let ending = canvas_by_command(&socket, 2, move |call| {
            if call["request"]["command"] == "say" {
                said.to_owned()
            } else {
                page.clone()
            }
        });
        let output = run(
            &args(&["say", "talk", "--item", "chat", "--stdin", "--wait", "5"]),
            &session_env(&socket).with_input(&b"Go on?"[..]),
        );
        assert_eq!(ending.join().unwrap().len(), 2);
        let Answer::Done(result) = output.answer() else {
            panic!("{:?}", output.answer());
        };
        assert_eq!(result["reply"], chat_event(4, "person", "chat", 2, "Yes."));
    }

    #[test]
    fn help_names_say_and_chat_with_what_each_takes() {
        for (name, takes) in [
            (
                "say",
                "canvas say <board> [--item <feed>] (--file <path> | --stdin) [--spans] [--wait <secs>]",
            ),
            (
                "chat",
                "canvas chat <board> [--title <title>] [--show] [--snapshot <path>]",
            ),
        ] {
            let Answer::Done(help) = help(&[name], &Env::default()) else {
                panic!("no help for `{name}`");
            };
            let command = &help["commands"][0];
            assert_eq!(command["name"], name);
            assert!(
                command["usage"].as_str().unwrap().starts_with(takes),
                "{command}"
            );
            assert!(
                command["example"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("canvas {name} "))
            );
            assert!(
                command["does"].as_str().unwrap().contains("feed"),
                "{command}"
            );
        }
    }

    #[test]
    fn working_sends_its_words_joined_and_its_time_and_done_takes_the_line_back() {
        let dir = TestDir::new("working");
        let socket = dir.join("c.sock");
        let canvas = canvas_by_command(&socket, 3, |call| {
            let request = &call["request"];
            let working = match request.get("words") {
                Some(words) => json!({
                    "words": words, "since": 1_765_400_030.25, "secs": request.get("secs").unwrap_or(&json!(60)),
                    "until": 1_765_400_630.25
                }),
                None => Value::Null,
            };
            json!({"ok": true, "result": {"working": working}}).to_string()
        });
        let env = session_env(&socket);

        let said = run(
            &args(&["working", "running", "the tests", "--secs", "300"]),
            &env,
        );
        let quoted = run(&args(&["working", "reading the plan"]), &env);
        let done = run(&args(&["working", "--done"]), &env);

        let calls = canvas.join().unwrap();
        assert_eq!(
            calls[0]["request"],
            json!({"command": "working", "words": "running the tests", "secs": 300})
        );
        assert_eq!(calls[0]["session"], "s1");
        assert_eq!(
            calls[1]["request"],
            json!({"command": "working", "words": "reading the plan"}),
            "the canvas gives the time when the command line gives none"
        );
        assert_eq!(calls[2]["request"], json!({"command": "working"}));
        // The canvas's answer is printed as it came.
        assert_eq!(
            said.line().unwrap(),
            r#"{"ok":true,"result":{"working":{"secs":300,"since":1765400030.25,"until":1765400630.25,"words":"running the tests"}}}"#
        );
        assert!(quoted.is_ok());
        assert_eq!(
            done.line().unwrap(),
            r#"{"ok":true,"result":{"working":null}}"#
        );
    }

    #[test]
    fn a_working_command_line_that_makes_no_request_is_refused_before_any_call() {
        // No canvas: a call would fail with `not_running`.
        let dir = TestDir::new("working-args");
        let env = session_env(&dir.join("c.sock"));
        let long = "a".repeat(161);
        for (line, code, says) in [
            (
                &["working"][..],
                Code::BadArguments,
                "needs what the agent works on",
            ),
            (
                &["working", "--secs", "30"],
                Code::BadArguments,
                "needs what the agent works on",
            ),
            (
                &["working", "x", "--done"],
                Code::BadArguments,
                "takes neither words nor `--secs`",
            ),
            (
                &["working", "--done", "--secs", "30"],
                Code::BadArguments,
                "takes neither words",
            ),
            (
                &["working", "x", "--secs", "soon"],
                Code::BadArguments,
                "is no number of seconds",
            ),
            (
                &["working", "x", "--secs", "-5"],
                Code::BadArguments,
                "is no number of seconds",
            ),
            (
                &["working", "x", "--secs", "0"],
                Code::BadContent,
                "out of range",
            ),
            (
                &["working", "x", "--secs", "3601"],
                Code::BadContent,
                "out of range",
            ),
            (&["working", " "], Code::BadContent, "blank"),
            (&["working", "one\ntwo"], Code::BadContent, "line end"),
            (&["working", &long], Code::TooLarge, "past the cap of 160"),
            (
                &["working", "x", "--words", "y"],
                Code::BadArguments,
                "no option `--words`",
            ),
        ] {
            let output = run(&args(line), &env);
            let failure = failure(&output);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        // And without a session, as the canvas would refuse it.
        let output = run(
            &args(&["working", "x"]),
            &Env::new([("CANVAS_SOCKET", dir.join("c.sock"))], None),
        );
        assert_eq!(failure(&output).code, Code::SessionRequired);
        // Its help says what ends the line.
        let Answer::Done(help) = help(&["working"], &Env::default()) else {
            panic!("no help for `working`");
        };
        let does = help["commands"][0]["does"].as_str().unwrap();
        for said in ["next change", "--done", "twice --secs", "160 bytes"] {
            assert!(does.contains(said), "{said}: {does}");
        }
    }

    #[test]
    fn working_on_a_canvas_from_before_the_line_says_that_the_canvas_is_older() {
        let dir = TestDir::new("working-older");
        let socket = dir.join("c.sock");
        let mut older = describe::description();
        older.build = "0.0.9".into();
        older.requests.retain(|command| command != "working");
        let said = described(&older);
        let canvas = canvas_by_command(&socket, 2, move |call| {
            match call["request"]["command"].as_str().unwrap() {
                "describe" => said.clone(),
                _ => r#"{"ok": false, "error": {"code": "bad_request", "message": "unknown variant `working`", "hint": "check the call"}}"#.to_owned(),
            }
        });

        let output = run(
            &args(&["working", "running the tests"]),
            &session_env(&socket),
        );

        canvas.join().unwrap();
        let lacks = failure(&output);
        assert_eq!(lacks.code, Code::OlderCanvas);
        assert!(
            lacks.message.contains("the request `working`"),
            "{}",
            lacks.message
        );
    }

    /// The commands of `calls`, in their order.
    fn commands_of(calls: &[Value]) -> Vec<&str> {
        calls
            .iter()
            .map(|call| call["request"]["command"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn content_put_of_a_model_sends_the_files_bytes_once_they_read_as_the_canvas_reads_a_model() {
        let dir = TestDir::new("content-put-model");
        let socket = dir.join("c.sock");
        let model = dir.join("triangle.glb");
        let bytes = content::tests::triangle_glb(&[]);
        fs::write(&model, &bytes).unwrap();
        let draco = dir.join("draco.glb");
        fs::write(
            &draco,
            content::tests::triangle_glb(&["KHR_draco_mesh_compression"]),
        )
        .unwrap();
        let hash = ContentHash::of(&bytes).to_string();
        let kept = json!({"ok": true, "result": {"hash": hash, "size": bytes.len()}}).to_string();
        let canvas = stand_in(&socket, &kept);
        let env = Env::new([("CANVAS_SOCKET", socket.clone().into_os_string())], None);

        let output = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "model",
                "--file",
                model.to_str().unwrap(),
            ]),
            &env,
        );
        let sent: Value = serde_json::from_str(&canvas.join().unwrap()).unwrap();
        assert_eq!(sent["request"]["command"], "content_put");
        let sent: Vec<u8> = serde_json::from_value::<Bytes>(sent["request"]["bytes"].clone())
            .unwrap()
            .0;
        assert_eq!(sent, bytes);
        assert_eq!(output.line().unwrap(), kept);

        // A model the canvas would refuse is refused before any call: no canvas listens now.
        let refused = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "model",
                "--file",
                draco.to_str().unwrap(),
            ]),
            &env,
        );
        let draco = failure(&refused);
        assert_eq!(draco.code, Code::BadContent);
        assert!(
            draco
                .message
                .contains("`KHR_draco_mesh_compression`, Draco mesh compression"),
            "{draco:?}"
        );
        // A scene is held as it is put: the store keeps none.
        let scene = run(
            &args(&[
                "content",
                "put",
                "--kind",
                "scene",
                "--file",
                model.to_str().unwrap(),
            ]),
            &env,
        );
        assert_eq!(failure(&scene).code, Code::BadArguments);
        let unknown = run(
            &args(&["content", "put", "--file", model.to_str().unwrap()]),
            &env,
        );
        assert!(
            failure(&unknown)
                .message
                .contains("or `model` for a scene's model")
        );
    }

    #[test]
    fn item_put_of_a_scene_keeps_the_models_its_nodes_name_by_file_first_and_names_each_by_its_hash()
     {
        let dir = TestDir::new("item-put-scene");
        let socket = dir.join("c.sock");
        let model = dir.join("triangle.glb");
        let bytes = content::tests::triangle_glb(&[]);
        fs::write(&model, &bytes).unwrap();
        let hash = ContentHash::of(&bytes).to_string();
        let scene = dir.join("scene.json");
        fs::write(
            &scene,
            json!({"nodes": [{"file": model.to_str().unwrap(), "turn": 30}], "size": [320, 200]})
                .to_string(),
        )
        .unwrap();
        let lacking = hash.clone();
        let canvas = canvas_by_command(&socket, 3, move |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "content_has" => json!({"lacking": [lacking]}),
                "content_put" => json!({"hash": lacking, "size": 136}),
                "item_put" => {
                    json!({"board": "plan", "item": "view", "revision": 2, "replaced": false})
                }
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let output = run(
            &args(&[
                "item",
                "put",
                "plan",
                "view",
                "--kind",
                "scene",
                "--file",
                scene.to_str().unwrap(),
                "--title",
                "The model",
            ]),
            &env,
        );

        assert!(output.is_ok(), "{:?}", output.answer());
        let calls = canvas.join().unwrap();
        assert_eq!(
            commands_of(&calls),
            ["content_has", "content_put", "item_put"]
        );
        assert_eq!(calls[0]["request"]["hashes"], json!([hash]));
        assert_eq!(
            calls[2]["request"]["item"],
            json!({"id": "view", "title": "The model", "content": {"kind": "scene",
                "nodes": [{"model": hash, "turn": 30.0}], "size": [320.0, 200.0]}})
        );
        // A scene by hash, or one with words for an image, is refused before any call.
        let env = Env::new([("CANVAS_SOCKET", dir.join("none.sock"))], None);
        for line in [
            &[
                "item", "put", "plan", "view", "--kind", "scene", "--hash", &hash,
            ][..],
            &[
                "item",
                "put",
                "plan",
                "view",
                "--kind",
                "scene",
                "--file",
                scene.to_str().unwrap(),
                "--alt",
                "a",
            ],
        ] {
            assert_eq!(
                failure(&run(&args(line), &env)).code,
                Code::BadArguments,
                "{line:?}"
            );
        }
    }

    #[test]
    fn a_documents_scene_and_canvas_show_of_a_model_send_the_model_once_and_name_it_by_its_hash() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = TestDir::new("show-model");
        let socket = dir.join("c.sock");
        let model = dir.join("chair.glb");
        let bytes = content::tests::triangle_glb(&[]);
        fs::write(&model, &bytes).unwrap();
        let hash = ContentHash::of(&bytes).to_string();
        let path = model.to_str().unwrap().to_owned();
        let document = dir.join("room.json");
        fs::write(
            &document,
            json!({"items": [{"id": "room", "content": {"kind": "scene",
                "nodes": [{"id": "a", "file": path}, {"id": "b", "file": path, "move": [2, 0, 0]}]}}]})
            .to_string(),
        )
        .unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let lacking = hash.clone();
        let canvas = canvas_by_command(&socket, 5, move |call| {
            let result = match call["request"]["command"].as_str().unwrap() {
                "content_has" if asked.fetch_add(1, Ordering::SeqCst) == 0 => {
                    json!({"lacking": [lacking]})
                }
                "content_has" => json!({"lacking": []}),
                "content_put" => json!({"hash": lacking, "size": 136}),
                "board_apply" => {
                    json!({"board": "b", "revision": 1, "created": true, "changed": true})
                }
                other => panic!("the command line sent `{other}`"),
            };
            json!({"ok": true, "result": result}).to_string()
        });
        let env = Env::new(
            [
                ("CANVAS_SOCKET", socket.clone().into_os_string()),
                ("CANVAS_SESSION", "s1".into()),
            ],
            None,
        );

        let applied = run(
            &args(&[
                "board",
                "apply",
                "room",
                "--file",
                document.to_str().unwrap(),
            ]),
            &env,
        );
        let shown = run(&args(&["show", &path]), &env);

        assert!(applied.is_ok(), "{:?}", applied.answer());
        let calls = canvas.join().unwrap();
        assert_eq!(
            commands_of(&calls),
            [
                "content_has",
                "content_put",
                "board_apply",
                "content_has",
                "board_apply"
            ],
            "the model travels once"
        );
        assert_eq!(
            calls[0]["request"]["hashes"],
            json!([hash]),
            "asked for once"
        );
        assert_eq!(
            calls[2]["request"]["items"][0]["content"],
            json!({"kind": "scene", "nodes": [{"id": "a", "model": hash}, {"id": "b", "model": hash,
                "move": [2.0, 0.0, 0.0]}]})
        );
        // `canvas show` shows the model alone, in a scene that frames it.
        assert_eq!(
            calls[4]["request"]["items"],
            json!([{"id": "chair", "title": "chair.glb", "content": {"kind": "scene", "nodes": [{"model": hash}]}}])
        );
        let Answer::Done(result) = shown.answer() else {
            panic!("not shown: {shown:?}");
        };
        assert_eq!(
            result["files"],
            json!([{"file": path, "item": "chair", "kind": "scene"}])
        );
    }
}
