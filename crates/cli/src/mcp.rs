//! `canvas mcp` (canvas #35): the command line as an MCP server on its standard input and output, for a harness that
//! runs an agent's tools but gives it no shell. It speaks JSON-RPC 2.0, one message a line, and offers three tools:
//!
//! - `canvas` runs one command line in this process ([`run_to`]), its words given as a list, and answers the one JSON
//!   object the command prints; `stdin` gives what `--stdin` reads, and `picture` adds the PNG a snapshot wrote.
//! - `canvas_help` gives the guides for agents as this build embeds them: a page of `docs/agent`, a section of
//!   `docs/protocol.md`, or what `canvas help` and `canvas kinds` print.
//! - `canvas_wait` waits for the person's next event, as `canvas wait --by person` does, for at most
//!   [`MAX_WAIT_SECS`] seconds: a harness may end a call that answers nothing for longer.
//!
//! The session is the one the server's environment names, `CANVAS_SESSION`, unless a command's `--session` names
//! another, and the rules are the shell's: a command reads and writes the files the user may, as `--file` and `--out`
//! name them. Each call of a tool runs on a thread of its own, at most [`MAX_CALLS`] at once, so that a wait holds no
//! other call up, and every message is written whole, as one line. Nothing else is written to the standard output, nor
//! read from the standard input: a command's `--stdin` reads the call's `stdin`. The server ends as its standard input
//! does, once the calls it took have answered.

use std::io::{self, BufRead, Write};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use serde_json::{Value, json};
use symbios_canvas_protocol::{Answer, Bytes, Code};

use crate::Env;
use crate::commands::{Output, run_to};

/// The revisions of MCP this server speaks, oldest first: a client that asks for one of them is answered with it, and
/// one that asks for another with the newest, which the client then takes or leaves.
const REVISIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// How many calls of tools run at once: one more is answered as a tool's failure until one ends.
pub const MAX_CALLS: usize = 16;

/// How long `canvas_wait` waits when the call does not say, in seconds.
pub const WAIT_SECS: u64 = 600;

/// The longest `canvas_wait` waits, in seconds. Claude Code ends a call that answers nothing for half an hour.
pub const MAX_WAIT_SECS: u64 = 1_200;

/// The largest picture `picture` adds, in bytes: a larger one is left at its path, which the answer names.
pub const MAX_PICTURE_BYTES: u64 = 4 * 1024 * 1024;

/// The most characters of the protocol page that `canvas_help` gives at once: a longer section gives its own words and
/// the names of its parts, each of which it gives on its own.
const MAX_SECTION_CHARS: usize = 40_000;

/// JSON-RPC's code for a line that is not JSON.
const PARSE_ERROR: i64 = -32_700;
/// JSON-RPC's code for a message that is no request.
const INVALID_REQUEST: i64 = -32_600;
/// JSON-RPC's code for a method the server does not have.
const METHOD_NOT_FOUND: i64 = -32_601;
/// JSON-RPC's code for parameters the method does not take, such as a tool's name the server does not have.
const INVALID_PARAMS: i64 = -32_602;
/// JSON-RPC's code for a failure inside the server.
const INTERNAL_ERROR: i64 = -32_603;

/// The guide's index page, which names the others.
const INDEX: &str = include_str!("../../../docs/agent/README.md");

/// The guide's other pages, by the names `canvas_help` takes.
const PAGES: [(&str, &str); 12] = [
    ("boards", include_str!("../../../docs/agent/boards.md")),
    ("person", include_str!("../../../docs/agent/person.md")),
    ("craft", include_str!("../../../docs/agent/craft.md")),
    ("code", include_str!("../../../docs/agent/code.md")),
    ("drawings", include_str!("../../../docs/agent/drawings.md")),
    ("3d", include_str!("../../../docs/agent/3d.md")),
    ("time", include_str!("../../../docs/agent/time.md")),
    ("sound", include_str!("../../../docs/agent/sound.md")),
    ("guitar", include_str!("../../../docs/agent/guitar.md")),
    ("slides", include_str!("../../../docs/agent/slides.md")),
    ("helpers", include_str!("../../../docs/agent/helpers.md")),
    ("kit", include_str!("../../../docs/agent/kit.md")),
];

/// The protocol's reference, from which `canvas_help` gives one section at a time.
const PROTOCOL: &str = include_str!("../../../docs/protocol.md");

/// What the server tells the agent as it starts, at most 4,096 characters, which Claude Code keeps.
const INSTRUCTIONS: &str = "symbios-canvas is a window on the person's desktop: you show them things on boards, and \
they answer you there, with chat lines, notes, presses and values. This server runs the canvas's command line, \
`canvas`, for the session its environment names (CANVAS_SESSION).\n\n\
Start with the tool `canvas`, args [\"status\"]; when no canvas runs, [\"start\"] starts one. Then read `canvas_help` \
with no topic: the guide for agents, which names its other pages. To show something, `canvas` with [\"show\", \
\"<board>\", \"--file\", \"<absolute path>\"]; for more, a board's whole document with [\"board\", \"apply\", ...] \
(`canvas_help` topic \"boards\").\n\n\
To hear the person, `canvas_wait`: it waits for their next event, 600 seconds unless `secs` says otherwise, and gives \
`next`, to pass as `since` to the next wait. Write in a chat with `canvas` [\"say\", \"<board>\", \"--stdin\"] and \
the line as `stdin`. Before work that takes more than a few seconds, say what you are at with `canvas` \
[\"working\", \"<a few words>\", \"--secs\", \"<n>\"]: the person's board says so until your next change.\n\n\
Boards last: [\"board\", \"list\"] lists the session's, and [\"board\", \"list\", \"--search\", \"<words>\"] finds \
one by what it holds.";

/// The `canvas` tool's description, at most 4,096 characters.
const CANVAS_TOOL: &str = "Runs one command of `canvas`, the command line of the person's canvas: a window on their \
desktop where you show them boards (texts, tables, charts, code, images, 3D views, sounds, slides) and where they \
answer you with chat lines, notes, presses and values. Give the words after `canvas` as `args`, one string a word, as \
a shell would split them: [\"status\"], [\"board\", \"list\"], [\"show\", \"plan\", \"--file\", \
\"/home/me/plan.md\"]. Every command answers one JSON object, {\"ok\": true, \"result\": ...}, or {\"ok\": false, \
\"error\": {\"code\": ..., \"message\": ..., \"hint\": ...}} as a tool error. `stdin` is the text a command reads \
with --stdin, such as [\"say\", \"chat\", \"--stdin\"], and what a script of the kit reads as its input; \
nothing else reads it. `picture`: true adds the PNG that \
`snapshot --out <path>`, or a change's `--snapshot <path>`, wrote, as an image to look at. The session is the \
server's (CANVAS_SESSION) unless --session names another. Paths are this machine's, read and written as the user \
may; a relative one is the server's working directory's, so give absolute ones. `canvas_help` explains the commands \
and the guides, and `canvas_wait` waits for the person. Not here: `watch` and `guitar quiz`, which print a line at a \
time; `wait`, which is `canvas_wait`; and `mcp`, which is this server.";

/// The `canvas_help` tool's description.
const HELP_TOOL: &str = "The canvas's guides for agents, as this build has them. With no topic: the index page, \
how to work with the person, which names the other pages. A page by its name: boards, person, craft, code, drawings, \
3d, time, sound, guitar, slides, helpers, kit. `protocol` lists the sections of the protocol's reference, and `protocol \
<section>`, such as `protocol board_apply` or `protocol Events`, gives one. A command, such as `board apply` or \
`say`, gives what `canvas help` prints for it; `kinds` lists the kinds of item, and `kinds <kind>`, such as `kinds \
image`, gives what one takes.";

/// The `canvas_wait` tool's description.
const WAIT_TOOL: &str = "Waits for the person's next event on the canvas, such as a chat line, a note, a press or a \
value they set, and answers as `canvas events` prints a page: {\"events\": [<event>], \"next\": <n>}, or no event \
when none came within `secs`, 600 unless given, 1 to 1,200. Pass `next` as `since` to the next wait, so that nothing \
is missed or read twice; without `since`, it reads on from the newest event you were given. `board` waits for one \
board's events; `by` for those that `person` (the default), `stand_in`, `agent` or `clock` set off, or `any`. Only \
the event it answers counts as given to you: those it reads past stay unread, for `canvas events`. Wait again once \
you have answered the person, to keep listening.";

/// Where the server writes its messages, one a line: the standard output, or a test's buffer.
type Out = Arc<Mutex<dyn Write + Send>>;

/// The server: the surroundings each command runs in but for its standard input, where it writes, and how many calls
/// of tools run.
#[derive(Clone)]
struct Server {
    env: Env,
    out: Out,
    running: Arc<AtomicUsize>,
}

/// Serves MCP on this process's standard input and output, with `env` as each command's surroundings but for its
/// standard input, until the standard input ends and every call it took has answered. A harness that is done with the
/// server closes its input and, as Claude Code does, stops what still runs with a signal.
pub fn serve(env: &Env) -> io::Result<()> {
    serve_from(io::stdin().lock(), Arc::new(Mutex::new(io::stdout())), env)
}

/// [`serve`], on `input` and `out` in place of the process's standard input and output, as a test runs it.
pub fn serve_from(
    input: impl BufRead,
    out: Arc<Mutex<dyn Write + Send>>,
    env: &Env,
) -> io::Result<()> {
    for call in serve_on(input, &out, env)? {
        // INTENTIONAL: a call that panicked was answered as a failure inside its thread already.
        let _ = call.join();
    }
    Ok(())
}

/// [`serve`] on `input` and `out`: the threads of the calls of tools that still run as `input` ends.
fn serve_on(mut input: impl BufRead, out: &Out, env: &Env) -> io::Result<Vec<JoinHandle<()>>> {
    let server = Server {
        env: env.clone(),
        out: Arc::clone(out),
        running: Arc::new(AtomicUsize::new(0)),
    };
    let mut calls = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(calls);
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match server.take(&line) {
            Taken::Answer(answer) => server.write(&answer),
            Taken::Call(call) => calls.push(call),
            Taken::Nothing => {}
        }
        calls.retain(|call| !call.is_finished());
    }
}

/// What a line from the client comes to.
enum Taken {
    /// An answer, to write now.
    Answer(Value),
    /// A call of a tool, which its thread answers.
    Call(JoinHandle<()>),
    /// Nothing to answer: a notification, or a response to a request of the server's, which sends none.
    Nothing,
}

impl Server {
    /// What `line` asks, as JSON-RPC: a request is answered, a notification is not.
    fn take(&self, line: &[u8]) -> Taken {
        let message: Value = match serde_json::from_slice(line) {
            Ok(message) => message,
            Err(error) => {
                return Taken::Answer(failed(
                    Value::Null,
                    PARSE_ERROR,
                    &format!("the line is not JSON: {error}"),
                ));
            }
        };
        let Some(fields) = message.as_object() else {
            return Taken::Answer(failed(
                Value::Null,
                INVALID_REQUEST,
                "a message is one JSON object a line; this server takes no batch",
            ));
        };
        let (Some(method), Some(id)) = (
            fields.get("method").and_then(Value::as_str),
            fields.get("id").cloned(),
        ) else {
            return Taken::Nothing;
        };
        let params = fields.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => Taken::Answer(done(id, &initialized(&params))),
            "ping" => Taken::Answer(done(id, &json!({}))),
            "tools/list" => Taken::Answer(done(id, &tools())),
            "tools/call" => self.call(id, &params),
            _ => Taken::Answer(failed(
                id,
                METHOD_NOT_FOUND,
                &format!("this server has no method `{method}`"),
            )),
        }
    }

    /// Runs the call of a tool `params` asks for on a thread of its own, which answers it as `id`; a tool the server
    /// does not have, and a call past [`MAX_CALLS`], are answered at once.
    fn call(&self, id: Value, params: &Value) -> Taken {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(tool) = Tool::named(name) else {
            return Taken::Answer(failed(
                id,
                INVALID_PARAMS,
                &format!(
                    "this server has no tool `{name}`; it has `canvas`, `canvas_help` and `canvas_wait`"
                ),
            ));
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if self.running.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return Taken::Answer(done(
                id,
                &tool_failed(&format!(
                    "{MAX_CALLS} calls of this server's tools run already; call again once one has answered"
                )),
            ));
        }
        let server = self.clone();
        let answered = id.clone();
        let spawned = thread::Builder::new()
            .name(format!("mcp {name}"))
            .spawn(move || {
                let _ending = Ending(Arc::clone(&server.running));
                let answer = match panic::catch_unwind(AssertUnwindSafe(|| {
                    tool.run(&arguments, &server.env)
                })) {
                    Ok(result) => done(answered, &result),
                    Err(_) => failed(
                        answered,
                        INTERNAL_ERROR,
                        "the tool failed inside the server; its standard error may say more",
                    ),
                };
                server.write(&answer);
            });
        match spawned {
            Ok(call) => Taken::Call(call),
            Err(error) => {
                self.running.fetch_sub(1, Ordering::SeqCst);
                Taken::Answer(failed(
                    id,
                    INTERNAL_ERROR,
                    &format!("the server could not start the call: {error}"),
                ))
            }
        }
    }

    /// Writes `message` whole, as one line, and flushes it; a client that went away is told on the standard error.
    fn write(&self, message: &Value) {
        let line = message.to_string();
        let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = writeln!(out, "{line}").and_then(|()| out.flush()) {
            eprintln!("canvas mcp: could not write an answer: {error}");
        }
    }
}

/// Counts a call of a tool as ended as it is dropped, however its thread ends.
struct Ending(Arc<AtomicUsize>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// JSON-RPC's answer to the request `id`: `result`.
fn done(id: Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// JSON-RPC's failure of the request `id`, or of a line that names none.
fn failed(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The answer to `initialize`: the revision the client asked for when this server speaks it, else the newest it does.
fn initialized(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let revision = asked
        .filter(|asked| REVISIONS.contains(asked))
        .unwrap_or(REVISIONS[REVISIONS.len() - 1]);
    json!({
        "protocolVersion": revision,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {
            "name": "symbios-canvas",
            "title": "symbios-canvas",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

/// The answer to `tools/list`: the three tools, each loaded with the agent's other tools rather than found on
/// demand, as they are few and the canvas is what the server is for.
fn tools() -> Value {
    let loaded = json!({"anthropic/alwaysLoad": true});
    json!({"tools": [
        {
            "name": "canvas",
            "title": "Canvas command",
            "description": CANVAS_TOOL,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "args": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "the words after `canvas`, one string a word, such as [\"board\", \"list\"]",
                    },
                    "stdin": {
                        "type": "string",
                        "description": "what the command reads with --stdin",
                    },
                    "picture": {
                        "type": "boolean",
                        "description": "add the PNG a snapshot of the command wrote, as an image",
                    },
                },
                "required": ["args"],
                "additionalProperties": false,
            },
            "annotations": {"destructiveHint": true, "openWorldHint": false},
            "_meta": loaded,
        },
        {
            "name": "canvas_help",
            "title": "Canvas guides",
            "description": HELP_TOOL,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "description": "none for the index; a page, `protocol [<section>]`, a command or `kinds [<kind>]`",
                    },
                },
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": false},
            "_meta": loaded,
        },
        {
            "name": "canvas_wait",
            "title": "Wait for the person",
            "description": WAIT_TOOL,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "the `next` of the last wait or page of events",
                    },
                    "secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_WAIT_SECS,
                        "description": "how long to wait at most, 600 unless given",
                    },
                    "board": {"type": "string", "description": "only this board's events"},
                    "by": {
                        "type": "string",
                        "enum": ["person", "stand_in", "agent", "clock", "any"],
                        "description": "only the events these set off; `person` unless given",
                    },
                },
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": false},
            "_meta": loaded,
        },
    ]})
}

/// A tool of the server's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// `canvas`.
    Canvas,
    /// `canvas_help`.
    Help,
    /// `canvas_wait`.
    Wait,
}

impl Tool {
    /// The tool named `name`, if the server has it.
    fn named(name: &str) -> Option<Self> {
        match name {
            "canvas" => Some(Self::Canvas),
            "canvas_help" => Some(Self::Help),
            "canvas_wait" => Some(Self::Wait),
            _ => None,
        }
    }

    /// Runs the tool with `arguments` in `env`: its result, a failure of the tool's included.
    fn run(self, arguments: &Value, env: &Env) -> Value {
        let ran = match self {
            Self::Canvas => canvas(arguments, env),
            Self::Help => help(arguments, env),
            Self::Wait => wait(arguments, env),
        };
        ran.unwrap_or_else(|why| tool_failed(&why))
    }
}

/// A tool's failure: `why`, as a JSON object as the command line's failures read, for the agent to read and mend.
fn tool_failed(why: &str) -> Value {
    let error = json!({"ok": false, "error": {"code": Code::BadArguments, "message": why}});
    json!({"content": [{"type": "text", "text": error.to_string()}], "isError": true})
}

/// The text field `name` of `arguments`; none when it is not there, and a failure when it is no text.
fn text<'a>(arguments: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{name}` is text")),
    }
}

/// The `canvas` tool: the command line `args` names run in this process, with `stdin` as its standard input, and its
/// answer, with the picture it wrote when `picture` asks for it.
fn canvas(arguments: &Value, env: &Env) -> Result<Value, String> {
    let words: Option<Vec<String>> = match arguments.get("args") {
        Some(Value::Array(words)) => words
            .iter()
            .map(|word| word.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    };
    let Some(mut words) = words else {
        return Err(
            "`args` is the list of the words after `canvas`, one string a word, such as [\"board\", \"list\"]"
                .to_owned(),
        );
    };
    // The program's own name is no word of the command's.
    if words.first().is_some_and(|first| first == "canvas") {
        words.remove(0);
    }
    if let Some(why) = not_here(&words) {
        return Err(why.to_owned());
    }
    let input = text(arguments, "stdin")?.unwrap_or("");
    let picture = match arguments.get("picture") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(picture)) => *picture,
        Some(_) => return Err("`picture` is true or false".to_owned()),
    };
    let env = env.clone().with_input(input.as_bytes().to_vec());
    let output = run_to(&words, &env, &mut io::sink());
    Ok(result(&output, picture))
}

/// Why the command `words` names does not run in the `canvas` tool, if it does not.
fn not_here(words: &[String]) -> Option<&'static str> {
    let first = words.first().map(String::as_str);
    let second = words.get(1).map(String::as_str);
    match (first, second) {
        (Some("watch"), _) => Some(
            "`canvas watch` prints a line an event without end, which one answer cannot hold: wait with the tool \
             `canvas_wait`, or read with [\"events\", \"--since\", \"<n>\", \"--wait\", \"<secs>\"]",
        ),
        (Some("guitar"), Some("quiz")) => Some(
            "`canvas guitar quiz` prints a line a question as the person answers in the window: run it from a shell",
        ),
        (Some("wait"), _) => Some(
            "`canvas wait` waits as long as it takes: use the tool `canvas_wait`, which waits up to 1,200 seconds",
        ),
        (Some("mcp"), _) => Some("`canvas mcp` is this server"),
        _ => None,
    }
}

/// The result of a tool that ran a command: its one JSON object as text, a tool's failure when the command failed,
/// and, when `picture` asks for it, the PNG the command wrote ([`picture_of`]).
fn result(output: &Output, picture: bool) -> Value {
    let line = match output.line() {
        Ok(line) => line,
        Err(error) => {
            return tool_failed(&format!("the answer could not be written as JSON: {error}"));
        }
    };
    let mut content = vec![json!({"type": "text", "text": line})];
    if picture && let Some(added) = picture_of(output.answer()) {
        content.push(added);
    }
    json!({"content": content, "isError": !output.is_ok()})
}

/// The PNG a command's `answer` says it wrote, as an image: at `path` for `canvas snapshot`, or at `snapshot`'s for
/// a change with `--snapshot`; or why it is not added, as text, when it is larger than [`MAX_PICTURE_BYTES`] or no
/// PNG. None for an answer that names no picture.
fn picture_of(answer: &Answer) -> Option<Value> {
    let Answer::Done(result) = answer else {
        return None;
    };
    let path = result
        .get("path")
        .or_else(|| result.get("snapshot")?.get("result")?.get("path"))
        .and_then(Value::as_str)?;
    let said = |why: String| Some(json!({"type": "text", "text": why}));
    let size = match std::fs::metadata(path) {
        Ok(file) => file.len(),
        Err(error) => return said(format!("the picture at {path} could not be read: {error}")),
    };
    if size > MAX_PICTURE_BYTES {
        return said(format!(
            "the picture at {path} holds {size} bytes, more than the {MAX_PICTURE_BYTES} a call adds; it stays there"
        ));
    }
    match std::fs::read(path) {
        Ok(png) if png.starts_with(b"\x89PNG\r\n\x1a\n") => {
            let data = serde_json::to_value(Bytes(png)).ok()?;
            Some(json!({"type": "image", "data": data, "mimeType": "image/png"}))
        }
        Ok(_) => said(format!("the file at {path} is no PNG")),
        Err(error) => said(format!("the picture at {path} could not be read: {error}")),
    }
}

/// The `canvas_help` tool: the guide's page, the protocol's section, or what `canvas help` or `canvas kinds` prints,
/// that `topic` names ([`guide`]).
fn help(arguments: &Value, env: &Env) -> Result<Value, String> {
    let topic = text(arguments, "topic")?.unwrap_or("");
    let text = guide(topic, env)?;
    Ok(json!({"content": [{"type": "text", "text": text}], "isError": false}))
}

/// What `canvas_help` gives for `topic`: the index page for none; a page of the guide by its name, with or without
/// `.md`; `protocol`, the protocol's sections, and `protocol <section>`, one ([`section`]); `kinds [<word>]`, as
/// `canvas kinds` prints it; and any other words as `canvas help` prints them, or else as `canvas kinds` does.
fn guide(topic: &str, env: &Env) -> Result<String, String> {
    let words: Vec<String> = topic.split_whitespace().map(str::to_owned).collect();
    let Some(first) = words.first() else {
        return Ok(format!(
            "The guide for agents. Its pages, for `canvas_help` by name: {}. A link to `../protocol.md` is \
             `protocol`, and its sections `protocol <section>`.\n\n{INDEX}",
            page_names()
        ));
    };
    let page = first
        .trim_start_matches("docs/agent/")
        .trim_start_matches("../")
        .trim_end_matches(".md")
        .to_lowercase();
    if words.len() == 1
        && let Some((_, text)) = PAGES.iter().find(|(name, _)| *name == page)
    {
        return Ok((*text).to_owned());
    }
    if page == "readme" || page == "index" {
        return guide("", env);
    }
    if page == "protocol" {
        return section(&words[1..].join(" "));
    }
    let printed = |words: &[String]| -> Result<String, Output> {
        let output = run_to(words, &env.clone().with_input(Vec::new()), &mut io::sink());
        if output.is_ok() {
            output.line().map_err(|_| output)
        } else {
            Err(output)
        }
    };
    if page == "kinds" {
        // The command by its own name: the word as it was given, such as `KINDS`, could be a script's of the kit,
        // which this tool never runs for more than its line.
        let mut kinds = vec!["kinds".to_owned()];
        kinds.extend(words[1..].iter().cloned());
        return printed(&kinds).map_err(|output| refusal(&output));
    }
    let mut asked = vec!["help".to_owned()];
    asked.extend(words.iter().cloned());
    match printed(&asked) {
        Ok(line) => Ok(line),
        // A script of the kit that may not run: why, as `canvas help <name>` says it.
        Err(output) if matches!(output.answer(), Answer::Failed(failure) if failure.code == Code::BadScript) => {
            Err(refusal(&output))
        }
        Err(_) => {
            let mut kinds = vec!["kinds".to_owned()];
            kinds.extend(words.iter().cloned());
            printed(&kinds).map_err(|_| {
                format!(
                    "no topic `{topic}`: give none for the index, a page ({}), `protocol [<section>]`, a command \
                     such as `board apply`, or `kinds [<kind>]`",
                    page_names()
                )
            })
        }
    }
}

/// The names of the guide's pages, for `canvas_help`.
fn page_names() -> String {
    PAGES
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The message of a command's failure, as its JSON line, for a tool's failure.
fn refusal(output: &Output) -> String {
    output.line().unwrap_or_else(|error| error.to_string())
}

/// One heading of the protocol's reference: where its line starts, its level, 2 for `##` or 3 for `###`, and its
/// words.
type Heading<'a> = (usize, usize, &'a str);

/// The headings of the protocol's reference, of levels 2 and 3, outside its code.
fn headings() -> Vec<Heading<'static>> {
    let mut found = Vec::new();
    let (mut at, mut code) = (0, false);
    for line in PROTOCOL.split_inclusive('\n') {
        let words = line.trim_end();
        if words.starts_with("```") {
            code = !code;
        } else if !code {
            if let Some(name) = words.strip_prefix("### ") {
                found.push((at, 3, name.trim()));
            } else if let Some(name) = words.strip_prefix("## ") {
                found.push((at, 2, name.trim()));
            }
        }
        at += line.len();
    }
    found
}

/// The section of the protocol's reference whose heading is `name`, whatever its case, or else the first whose heading
/// holds it, from its heading to the next of its level or above; one longer than [`MAX_SECTION_CHARS`] gives its own
/// words and the names of its parts. With no name, the headings, as a list.
fn section(name: &str) -> Result<String, String> {
    let headings = headings();
    let wanted = name.trim().trim_start_matches('#').trim().to_lowercase();
    if wanted.is_empty() {
        let mut list = String::from(
            "The protocol's reference, docs/protocol.md, by its sections: ask for one with `protocol <section>`.\n",
        );
        for (_, level, words) in &headings {
            list.push_str(if *level == 2 { "\n- " } else { "\n  - " });
            list.push_str(words);
        }
        return Ok(list);
    }
    let found = headings
        .iter()
        .position(|(_, _, words)| words.to_lowercase() == wanted)
        .or_else(|| {
            headings
                .iter()
                .position(|(_, _, words)| words.to_lowercase().contains(&wanted))
        })
        .ok_or_else(|| {
            format!("the protocol's reference has no section `{name}`: `protocol` lists them")
        })?;
    let (start, level, _) = headings[found];
    let end = headings[found + 1..]
        .iter()
        .find(|(_, other, _)| *other <= level)
        .map_or(PROTOCOL.len(), |(at, _, _)| *at);
    let whole = &PROTOCOL[start..end];
    let parts: Vec<&Heading<'_>> = headings[found + 1..]
        .iter()
        .take_while(|(at, _, _)| *at < end)
        .collect();
    if whole.chars().count() <= MAX_SECTION_CHARS || parts.is_empty() {
        return Ok(whole.to_owned());
    }
    let own = parts.first().map_or(end, |(at, _, _)| *at);
    let mut text = PROTOCOL[start..own].to_owned();
    text.push_str("\nIts parts, each for `protocol <section>`:\n");
    for (_, _, words) in parts {
        text.push_str("\n- ");
        text.push_str(words);
    }
    Ok(text)
}

/// The `canvas_wait` tool: `canvas wait`, for `by` and for `secs` at most, from `since` and on `board` when given.
fn wait(arguments: &Value, env: &Env) -> Result<Value, String> {
    let whole = |name: &str, least: u64, most: u64| -> Result<Option<u64>, String> {
        match arguments.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_u64()
                .filter(|number| (least..=most).contains(number))
                .map(Some)
                .ok_or_else(|| format!("`{name}` is a whole number from {least} to {most}")),
        }
    };
    let secs = whole("secs", 1, MAX_WAIT_SECS)?.unwrap_or(WAIT_SECS);
    let since = whole("since", 0, u64::MAX)?;
    let board = text(arguments, "board")?;
    let by = text(arguments, "by")?.unwrap_or("person");
    let mut words = vec!["wait".to_owned(), "--for".to_owned(), secs.to_string()];
    match by {
        "any" => {}
        "person" | "stand_in" | "agent" | "clock" => {
            words.extend(["--by".to_owned(), by.to_owned()]);
        }
        _ => {
            return Err(format!(
                "`by` is `person`, `stand_in`, `agent`, `clock` or `any`, not `{by}`"
            ));
        }
    }
    if let Some(since) = since {
        words.extend(["--since".to_owned(), since.to_string()]);
    }
    if let Some(board) = board {
        words.extend(["--board".to_owned(), board.to_owned()]);
    }
    let output = run_to(&words, &env.clone().with_input(Vec::new()), &mut io::sink());
    Ok(result(&output, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server run over `lines`, one message each, in `env`, once every call has answered: each line it wrote,
    /// read as JSON, in the order of the ids of the requests, the answers without one last.
    fn served(lines: &[Value], env: &Env) -> Vec<Value> {
        let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let out: Out = buffer.clone();
        let calls = serve_on(input.as_bytes(), &out, env).unwrap();
        for call in calls {
            call.join().unwrap();
        }
        let written = buffer.lock().unwrap().clone();
        let mut answers: Vec<Value> = String::from_utf8(written)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        answers.sort_by_key(|answer| answer["id"].as_u64().unwrap_or(u64::MAX));
        answers
    }

    /// A request of `method` with `params`, numbered `id`.
    fn request(id: u64, method: &str, params: &Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    /// A call of the tool `name` with `arguments`, numbered `id`.
    fn call(id: u64, name: &str, arguments: &Value) -> Value {
        request(
            id,
            "tools/call",
            &json!({"name": name, "arguments": arguments}),
        )
    }

    /// The text of the first block of a tool's `result`, and whether it is a failure.
    fn said(answer: &Value) -> (&str, bool) {
        let result = &answer["result"];
        (
            result["content"][0]["text"].as_str().unwrap(),
            result["isError"].as_bool().unwrap(),
        )
    }

    /// Surroundings with no canvas to reach: a socket where none listens.
    fn nowhere() -> Env {
        Env::new(
            [
                ("CANVAS_SOCKET", "/nonexistent/canvas-mcp-test.sock"),
                ("CANVAS_SESSION", "desk"),
            ],
            None,
        )
    }

    #[test]
    fn it_answers_initialize_ping_and_the_list_of_tools_and_nothing_to_a_notification() {
        let answers = served(
            &[
                request(
                    1,
                    "initialize",
                    &json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t"}}),
                ),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                request(
                    2,
                    "initialize",
                    &json!({"protocolVersion": "2026-07-28", "capabilities": {}}),
                ),
                request(3, "ping", &json!({})),
                request(4, "tools/list", &json!({})),
                request(5, "resources/list", &json!({})),
            ],
            &nowhere(),
        );

        assert_eq!(answers.len(), 5, "{answers:?}");
        let started = &answers[0]["result"];
        assert_eq!(started["protocolVersion"], "2025-06-18");
        assert_eq!(started["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(started["serverInfo"]["name"], "symbios-canvas");
        assert!(INSTRUCTIONS.chars().count() <= 4_096);
        assert_eq!(
            answers[1]["result"]["protocolVersion"], "2025-11-25",
            "a revision it does not speak is answered with its newest"
        );
        assert_eq!(answers[2]["result"], json!({}));
        let tools = answers[3]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["canvas", "canvas_help", "canvas_wait"]);
        for tool in tools {
            assert!(tool["description"].as_str().unwrap().chars().count() <= 4_096);
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert_eq!(tool["_meta"]["anthropic/alwaysLoad"], true);
        }
        assert_eq!(answers[4]["error"]["code"], METHOD_NOT_FOUND);
    }

    #[test]
    fn a_line_that_is_not_one_request_is_answered_with_json_rpcs_failure() {
        let answers = served(
            &[
                json!("not an object"),
                json!([request(1, "ping", &json!({}))]),
                call(2, "nothing", &json!({})),
            ],
            &nowhere(),
        );
        let mut raw = served_raw(b"{\"jsonrpc\": \"2.0\", \"id\": 7, \"method\"\n");
        raw.extend(answers);

        let codes: Vec<i64> = raw
            .iter()
            .map(|answer| answer["error"]["code"].as_i64().unwrap())
            .collect();
        assert_eq!(
            codes,
            [
                PARSE_ERROR,
                INVALID_PARAMS,
                INVALID_REQUEST,
                INVALID_REQUEST
            ]
        );
        assert!(raw.iter().all(|answer| answer["jsonrpc"] == "2.0"));
    }

    /// The server run over `bytes` as they are: each line it wrote, read as JSON.
    fn served_raw(bytes: &[u8]) -> Vec<Value> {
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let out: Out = buffer.clone();
        serve_on(bytes, &out, &nowhere()).unwrap();
        let written = buffer.lock().unwrap().clone();
        String::from_utf8(written)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn the_canvas_tool_runs_a_command_and_refuses_those_that_print_more_than_one_answer() {
        let answers = served(
            &[
                call(1, "canvas", &json!({"args": ["help", "board", "list"]})),
                call(2, "canvas", &json!({"args": ["canvas", "status"]})),
                call(3, "canvas", &json!({"args": ["watch"]})),
                call(4, "canvas", &json!({"args": ["guitar", "quiz"]})),
                call(5, "canvas", &json!({"args": ["wait", "--for", "5"]})),
                call(6, "canvas", &json!({"args": ["mcp"]})),
                call(7, "canvas", &json!({"args": "board list"})),
                call(8, "canvas", &json!({"args": ["status"], "picture": "yes"})),
            ],
            &nowhere(),
        );

        let (help, failed) = said(&answers[0]);
        assert!(!failed);
        let help: Value = serde_json::from_str(help).unwrap();
        assert_eq!(help["result"]["commands"][0]["name"], "board list");
        let (status, failed) = said(&answers[1]);
        assert!(failed, "no canvas runs");
        let status: Value = serde_json::from_str(status).unwrap();
        assert_eq!(status["error"]["code"], "not_running");
        for (answer, words) in answers[2..].iter().zip([
            "canvas_wait",
            "from a shell",
            "canvas_wait",
            "this server",
            "`args` is the list",
            "`picture` is true or false",
        ]) {
            let (text, failed) = said(answer);
            assert!(failed && text.contains(words), "{text}");
            let error: Value = serde_json::from_str(text).unwrap();
            assert_eq!(error["error"]["code"], "bad_arguments");
        }
    }

    #[test]
    fn the_canvas_tools_stdin_is_what_a_command_reads_and_never_the_servers_own() {
        let dir = std::env::temp_dir().join(format!("canvas-mcp-stdin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("chart.json");
        let answers = served(
            &[call(
                1,
                "canvas",
                &json!({
                    "args": ["chart", "--write", out.to_str().unwrap(), "--stdin"],
                    "stdin": "build,seconds\n0.26.1,48\n0.26.2,41\n",
                }),
            )],
            &nowhere(),
        );

        let (text, failed) = said(&answers[0]);
        let written = std::fs::read(&out);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!failed, "{text}");
        let answer: Value = serde_json::from_str(text).unwrap();
        assert_eq!(answer["result"]["chart"]["kind"], "bar");
        assert!(written.is_ok());
    }

    #[test]
    fn a_script_of_the_kit_runs_through_the_canvas_tool_with_the_tools_stdin_and_never_the_servers()
    {
        let kit = crate::scripts::tests::Kit::new("mcp-kit");
        kit.put(
            "echo",
            r#"read line; echo "{\"ok\": true, \"result\": \"$line\"}""#,
        );
        kit.put(
            "fails",
            r#"echo '{"ok": false, "error": {"code": "mine", "message": "m", "hint": "h"}}'; exit 1"#,
        );
        let answers = served(
            &[
                call(
                    1,
                    "canvas",
                    &json!({"args": ["echo"], "stdin": "from the tool\n"}),
                ),
                call(2, "canvas", &json!({"args": ["echo"]})),
                call(3, "canvas", &json!({"args": ["fails"]})),
            ],
            &kit.env(),
        );

        let (text, failed) = said(&answers[0]);
        assert!(!failed, "{text}");
        let answer: Value = serde_json::from_str(text).unwrap();
        assert_eq!(answer["result"], "from the tool");
        let (text, failed) = said(&answers[1]);
        assert!(!failed, "{text}");
        let answer: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            answer["result"], "",
            "without `stdin`, the script reads nothing"
        );
        let (text, failed) = said(&answers[2]);
        assert!(failed, "{text}");
        let answer: Value = serde_json::from_str(text).unwrap();
        assert_eq!(answer["error"]["code"], "mine", "the script's own failure");
    }

    #[test]
    fn the_help_tool_asks_a_script_of_the_kit_for_its_line_and_never_runs_one_for_more() {
        let kit = crate::scripts::tests::Kit::new("mcp-kit-help");
        let worked = kit.dir().join("worked");
        let work = format!(
            "touch {}; echo '{{\"ok\": true, \"result\": \"worked\"}}'",
            worked.display()
        );
        // A script named as a command of the canvas is, in other letters, and one that says what it does.
        kit.put("KINDS", &work);
        kit.put(
            "tidy",
            &format!(
                "if [ \"$1\" = \"--describe\" ]; then echo 'tidies the desk'; exit 0; fi\n{work}"
            ),
        );
        kit.put_as("shared", 0o770, &work);
        let env = kit.env();

        assert_eq!(
            guide("KINDS image", &env).unwrap(),
            guide("kinds image", &env).unwrap(),
            "what `canvas kinds image` prints"
        );
        assert_eq!(guide("KINDS", &env).unwrap(), guide("kinds", &env).unwrap());
        let tidy: Value = serde_json::from_str(&guide("tidy", &env).unwrap()).unwrap();
        assert_eq!(tidy["result"]["commands"][0]["does"], "tidies the desk");
        // One that may not run says why, as `canvas help shared` does.
        let shared = guide("shared", &env).unwrap_err();
        assert!(
            shared.contains("bad_script") && shared.contains("chmod go-w"),
            "{shared}"
        );
        assert!(
            guide("nothing-of-the-kind", &env)
                .unwrap_err()
                .starts_with("no topic")
        );
        assert!(!worked.exists(), "no script did its work");
    }

    #[test]
    fn a_picture_a_command_wrote_is_added_as_an_image_when_asked_for() {
        let dir = std::env::temp_dir().join(format!("canvas-mcp-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("plan.png");
        let bytes = b"\x89PNG\r\n\x1a\nthe rest".to_vec();
        std::fs::write(&png, &bytes).unwrap();
        let text = dir.join("plan.txt");
        std::fs::write(&text, b"no picture").unwrap();
        let path = png.to_str().unwrap();

        let taken = picture_of(&Answer::Done(json!({"path": path, "width": 4})));
        let changed = picture_of(&Answer::Done(
            json!({"board": "plan", "snapshot": {"ok": true, "result": {"path": path}}}),
        ));
        let none = picture_of(&Answer::Done(json!({"board": "plan"})));
        let not_png = picture_of(&Answer::Done(json!({"path": text.to_str().unwrap()})));
        let output = Output::Made(Answer::Done(json!({"path": path})));
        let with = result(&output, true);
        let without = result(&output, false);
        std::fs::remove_dir_all(&dir).unwrap();

        let image = taken.unwrap();
        assert_eq!(image["type"], "image");
        assert_eq!(image["mimeType"], "image/png");
        assert_eq!(image["data"], serde_json::to_value(Bytes(bytes)).unwrap());
        assert_eq!(changed.unwrap(), image);
        assert_eq!(none, None);
        assert!(
            not_png.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("no PNG")
        );
        assert_eq!(with["content"].as_array().unwrap().len(), 2);
        assert_eq!(without["content"].as_array().unwrap().len(), 1);
        assert_eq!(with["isError"], false);
    }

    #[test]
    fn the_help_tool_gives_the_guides_pages_the_protocols_sections_and_the_commands_help() {
        let env = nowhere();
        let index = guide("", &env).unwrap();
        assert!(index.contains("boards, person, craft") && index.ends_with(INDEX));
        assert_eq!(guide("boards", &env).unwrap(), PAGES[0].1);
        assert_eq!(guide("boards.md", &env).unwrap(), PAGES[0].1);
        assert!(
            guide("kit", &env)
                .unwrap()
                .starts_with("# Scripts in the kit\n")
        );
        // Every page the index's table of topics names is one the tool gives.
        for (name, _) in PAGES {
            assert!(
                INDEX.contains(&format!("| [{name}.md]({name}.md) |")),
                "{name}"
            );
        }
        assert_eq!(guide("README.md", &env).unwrap(), index);
        let sections = guide("protocol", &env).unwrap();
        assert!(sections.contains("\n- Keeping boards") && sections.contains("\n  - board_apply"));
        let apply = guide("protocol board_apply", &env).unwrap();
        assert!(apply.starts_with("### board_apply\n"), "{}", &apply[..40]);
        assert!(!apply.contains("\n### board_patch"));
        // A section longer than one answer gives its own words and its parts' names.
        let requests = guide("protocol Every request", &env).unwrap();
        assert!(requests.chars().count() <= MAX_SECTION_CHARS);
        assert!(requests.contains("\n- board_apply"), "{requests}");
        for (_, level, words) in headings() {
            let part = section(words).unwrap();
            assert!(
                part.chars().count() <= MAX_SECTION_CHARS + 2_000,
                "{level} {words}"
            );
        }
        let command: Value = serde_json::from_str(&guide("board apply", &env).unwrap()).unwrap();
        assert_eq!(command["result"]["commands"][0]["name"], "board apply");
        let kind: Value = serde_json::from_str(&guide("image", &env).unwrap()).unwrap();
        assert_eq!(kind["ok"], true, "a kind falls back to `canvas kinds`");
        let kinds: Value = serde_json::from_str(&guide("kinds image", &env).unwrap()).unwrap();
        assert_eq!(kinds, kind);
        let missing = guide("no such thing", &env).unwrap_err();
        assert!(missing.contains("no topic"), "{missing}");
        assert!(section("nothing like it").is_err());
    }

    #[test]
    fn the_wait_tool_waits_for_the_person_by_default_and_refuses_what_it_does_not_take() {
        let answers = served(
            &[
                call(1, "canvas_wait", &json!({})),
                call(2, "canvas_wait", &json!({"secs": 0})),
                call(3, "canvas_wait", &json!({"secs": MAX_WAIT_SECS + 1})),
                call(4, "canvas_wait", &json!({"by": "someone"})),
                call(5, "canvas_wait", &json!({"since": -1})),
                call(6, "canvas_wait", &json!({"board": 3})),
            ],
            &nowhere(),
        );

        let (text, failed) = said(&answers[0]);
        let first: Value = serde_json::from_str(text).unwrap();
        assert!(failed);
        assert_eq!(
            first["error"]["code"], "not_running",
            "it ran `canvas wait`"
        );
        for (answer, words) in answers[1..].iter().zip([
            "`secs` is a whole number from 1 to 1200",
            "`secs` is a whole number from 1 to 1200",
            "`by` is",
            "`since` is a whole number",
            "`board` is text",
        ]) {
            let (text, failed) = said(answer);
            assert!(failed && text.contains(words), "{text}");
        }
    }

    #[test]
    fn calls_past_the_most_at_once_are_refused_until_one_ends() {
        let server = Server {
            env: nowhere(),
            out: Arc::new(Mutex::new(Vec::<u8>::new())),
            running: Arc::new(AtomicUsize::new(MAX_CALLS)),
        };

        let Taken::Answer(answer) = server.call(json!(1), &json!({"name": "canvas_help"})) else {
            panic!("a call past the most ran");
        };

        let (text, failed) = said(&answer);
        assert!(failed && text.contains("run already"), "{text}");
        assert_eq!(server.running.load(Ordering::SeqCst), MAX_CALLS);
    }
}
