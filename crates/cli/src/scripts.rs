//! Scripts in the kit (canvas #80): when no command of this build has the name, `canvas <name>` runs the executable
//! `canvas-<name>` from the kit's directory, as git runs `git-<name>`. So a one-off that proved itself becomes a
//! command of the person's canvas without becoming a module of this crate.
//!
//! - The directory is the one `CANVAS_KIT` names, an absolute path, or `symbios-canvas/kit` in `XDG_CONFIG_HOME`, or
//!   in `~/.config` ([`kit_dir`]). One directory, never the `PATH`: what runs as a canvas command is what the person
//!   put there.
//! - A script is a regular file named `canvas-<name>`, `<name>` as an id is written, which its owner may run and
//!   which begins with `#!` or is a program. Neither it, nor the kit's directory, nor the directory a link leads into
//!   may be writable by its group or by others, so that nobody else chooses what the person's command line runs
//!   ([`find`]). What a command of the canvas writes is a new file, without the right to run, in the place of the one
//!   that was there, so none makes a script or changes one.
//! - It runs with the words after its name as they are, its own to read, with the command line's environment, and
//!   so its session's `CANVAS_SESSION` and `CANVAS_SOCKET`, with `CANVAS_CLI`, where this command line is, and with
//!   the command line's standard input and standard error ([`run`]).
//! - What holds for a command holds for it: ONE JSON object on stdout, `{"ok": true, "result": ...}` or `{"ok":
//!   false, "error": {"code": ..., "message": ..., "hint": ...}}`, and the exit code 0 when it worked and another when
//!   it did not. The command line reads what the script printed and checks both; a script that keeps to neither is
//!   answered [`Code::BadScript`], with what it did, so that whoever calls a canvas command reads one answer whatever
//!   ran. An answer is printed as the script printed it, on one line.
//! - `canvas help` lists the kit's scripts, each with the line it prints for `--describe` ([`listed`]), which it must
//!   print within [`DESCRIBE_WITHIN`] and do nothing else for. A script whose file does not say `--describe` in its
//!   first MiB is not run to ask ([`takes_describe`]): it would do its work each time someone asked for help. A
//!   command line that a script runs while it is asked lists the kit without asking in turn, so that a script which
//!   reaches `canvas help` then starts no chain of scripts asking scripts.
//!
//! A built-in command always wins: a script whose name a command or a group of commands has never runs, and the list
//! says so.

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use symbios_canvas_protocol::{Answer, Code, Failure, Id};

use crate::client::Reply;
use crate::env::{Env, Handed};

/// The variable that names the kit's directory, in place of the one in the person's configuration.
pub const KIT_VAR: &str = "CANVAS_KIT";

/// The variable that tells a script where the command line that runs it is, so that it calls the canvas with the
/// same build.
pub const CLI_VAR: &str = "CANVAS_CLI";

/// The variable that counts how deep scripts run one another, through the command line.
const DEPTH_VAR: &str = "CANVAS_KIT_DEPTH";

/// How deep scripts may run one another: a script that runs `canvas <its own name>` would never end.
const MOST_DEPTH: u32 = 8;

/// The variable a script finds set while it is asked for its line. A command line that finds it set, one the script
/// ran or anything it started did, lists the kit without asking its scripts in turn: a script that reaches `canvas
/// help` while it is asked would have every script asked again, each of which asks every script, without end.
const ASKED_VAR: &str = "CANVAS_KIT_ASKED";

/// What a script's file name begins with, before the name it runs by.
const PREFIX: &str = "canvas-";

/// The most bytes of an answer a script prints: as much as the longest call line the canvas reads.
const MOST_ANSWER_BYTES: u64 = 16 * 1024 * 1024;

/// How long a script has to print its line for `--describe`, and to end.
pub const DESCRIBE_WITHIN: Duration = Duration::from_secs(2);

/// How long this build gives a script for its line: [`DESCRIBE_WITHIN`]. This crate's own tests give a minute, as
/// they run beside one another, each starting processes, on a machine that may be busy, and none is to fail because
/// a script was slow to start; what a slow script is told they test with a time of their own.
const fn patience() -> Duration {
    if cfg!(test) {
        Duration::from_secs(60)
    } else {
        DESCRIBE_WITHIN
    }
}

/// The most characters of a script's line for `--describe` that `canvas help` prints.
const MOST_DESCRIBE_CHARS: usize = 200;

/// The most bytes read of what a script prints for `--describe`.
const MOST_DESCRIBE_BYTES: u64 = 4_096;

/// The most scripts `canvas help` lists, and asks to describe themselves at once.
const MOST_LISTED: usize = 32;

/// The option a script prints its one line for.
const DESCRIBE: &str = "--describe";

/// The most bytes of a script's file that are searched for [`DESCRIBE`] before it is run with it.
const MOST_SEARCHED_BYTES: u64 = 1024 * 1024;

/// How to write a script, for a failure's hint.
const RULES: &str = "a script of the kit prints one JSON object on stdout, {\"ok\": true, \"result\": ...} or {\"ok\": \
                     false, \"error\": {\"code\": ..., \"message\": ..., \"hint\": ...}}, exits with 0 when ok and with \
                     1 when not, and writes anything for a person to stderr (docs/agent/kit.md)";

/// A script of the kit that may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// The name it runs by: `canvas <name>`.
    pub name: String,
    /// Its file.
    pub path: PathBuf,
}

/// Where the kit's scripts are: the directory `CANVAS_KIT` names, which must be an absolute path
/// ([`Code::BadArguments`]) and counts as unset when empty; or `symbios-canvas/kit` in `XDG_CONFIG_HOME` when that is
/// an absolute path, or in `~/.config`. None without a home to look in.
pub fn kit_dir(env: &Env) -> Result<Option<PathBuf>, Failure> {
    let set = |name: &str| env.var(name).filter(|value| !value.is_empty());
    if let Some(named) = set(KIT_VAR).map(PathBuf::from) {
        if !named.is_absolute() {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "{KIT_VAR} is `{}`, which is not an absolute path",
                    named.display()
                ),
                format!(
                    "set {KIT_VAR} to an absolute path, or unset it for the kit in the configuration directory"
                ),
            ));
        }
        return Ok(Some(named));
    }
    let absolute = |name: &str| set(name).map(PathBuf::from).filter(|dir| dir.is_absolute());
    Ok(absolute("XDG_CONFIG_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".config")))
        .map(|config| config.join("symbios-canvas").join("kit")))
}

/// Whether `word` can name a script: it is written as an id is, 1 to 64 ASCII letters, digits, `-` and `_`, starting
/// with a letter or a digit, so that it names one file in the kit's directory and no path.
pub fn is_name(word: &str) -> bool {
    Id::new(word).is_ok()
}

/// The script `canvas-<name>` of the kit, when the kit's directory holds a file of that name: `Ok(None)` when `name`
/// is no name a script has, when there is no kit, or no such file in it. A file that is there and may not run is
/// refused with [`Code::BadScript`], which says why ([`why_not`]), rather than passed over as an unknown command, so
/// that its author learns what to mend.
pub fn find(name: &str, env: &Env) -> Result<Option<Script>, Failure> {
    if !is_name(name) {
        return Ok(None);
    }
    let Some(dir) = kit_dir(env)? else {
        return Ok(None);
    };
    let path = dir.join(format!("{PREFIX}{name}"));
    if fs::symlink_metadata(&path).is_err() {
        return Ok(None);
    }
    match why_not(&dir, &path) {
        None => Ok(Some(Script {
            name: name.to_owned(),
            path,
        })),
        Some((why, mend)) => Err(Failure::new(
            Code::BadScript,
            format!(
                "`canvas {name}` is the kit's script {}, which does not run: {why}",
                path.display()
            ),
            mend,
        )),
    }
}

/// Why the file at `path`, in the kit's directory `dir`, may not run as a script, and how to mend it; none when it
/// may. The directory and the file, as a link leads to it, may be written by their owner alone, and so may the
/// directory a link leads into, as whoever can write one of them chooses what the person's command line runs. The
/// file is a regular one its owner may run, and says itself what runs it ([`names_its_program`]).
fn why_not(dir: &Path, path: &Path) -> Option<(String, String)> {
    let others_write = |mode: u32| mode & 0o022 != 0;
    match fs::metadata(dir) {
        Ok(found) if !found.is_dir() => {
            return Some((
                format!("the kit, {}, is no directory", dir.display()),
                format!("make the kit a directory, or name another with {KIT_VAR}"),
            ));
        }
        Ok(found) if others_write(found.permissions().mode()) => {
            return Some((
                format!(
                    "the kit's directory, {}, can be written by its group or by others, who could then choose what \
                     runs",
                    dir.display()
                ),
                format!("run `chmod go-w {}`", dir.display()),
            ));
        }
        Ok(_) => {}
        Err(error) => {
            return Some((
                format!(
                    "the kit's directory, {}, does not read: {error}",
                    dir.display()
                ),
                "check that the directory is there and can be read".to_owned(),
            ));
        }
    }
    let found = match fs::metadata(path) {
        Ok(found) => found,
        Err(error) => {
            return Some((
                format!("it does not read: {error}"),
                "check that the file is there, and that a link leads to one".to_owned(),
            ));
        }
    };
    let mode = found.permissions().mode();
    if !found.is_file() {
        return Some((
            "it is no regular file".to_owned(),
            "a script is a file, or a link to one".to_owned(),
        ));
    }
    if others_write(mode) {
        return Some((
            "it can be written by its group or by others, who could then choose what runs"
                .to_owned(),
            format!("run `chmod go-w {}`", path.display()),
        ));
    }
    if mode & 0o100 == 0 {
        return Some((
            "its owner may not run it".to_owned(),
            format!("run `chmod u+x {}`", path.display()),
        ));
    }
    // A link's file lies in another directory, where whoever can write may put another file in its place.
    if fs::symlink_metadata(path).is_ok_and(|link| link.file_type().is_symlink()) {
        let file = fs::canonicalize(path);
        let lies_in = file.as_deref().ok().and_then(Path::parent);
        match lies_in.map(|lies_in| (lies_in, fs::metadata(lies_in))) {
            Some((_, Ok(found))) if !others_write(found.permissions().mode()) => {}
            Some((lies_in, Ok(_))) => {
                return Some((
                    format!(
                        "it is a link into {}, which can be written by its group or by others, who could then \
                         choose what runs",
                        lies_in.display()
                    ),
                    format!(
                        "run `chmod go-w {}`, or put the file itself into the kit",
                        lies_in.display()
                    ),
                ));
            }
            _ => {
                return Some((
                    "it is a link, and the directory its file lies in does not read".to_owned(),
                    "put the file itself into the kit".to_owned(),
                ));
            }
        }
    }
    match names_its_program(path) {
        Ok(true) => None,
        Ok(false) => Some((
            "it does not begin with `#!` and the program that runs it, and is no program itself"
                .to_owned(),
            "make its first line `#!/bin/sh`, `#!/usr/bin/env python3` or the like".to_owned(),
        )),
        Err(error) => Some((
            format!("it does not read: {error}"),
            format!("run `chmod u+r {}`", path.display()),
        )),
    }
}

/// Whether the file at `path` says itself what runs it: it begins with `#!`, a script's first line, or it is a
/// program the system runs (ELF). No other file is started, so that no shell is ever asked to make sense of a file
/// that came to lie in the kit, such as a document or a picture written over a script: where a file is started
/// through `execvp`, one that the system refuses is handed to `/bin/sh`.
fn names_its_program(path: &Path) -> io::Result<bool> {
    let mut start = Vec::new();
    fs::File::open(path)?.take(4).read_to_end(&mut start)?;
    Ok(start.starts_with(b"#!") || start == b"\x7fELF")
}

/// How deep scripts have run one another to reach this command line, as [`DEPTH_VAR`] says; 0 when it does not.
fn depth(env: &Env) -> u32 {
    env.var(DEPTH_VAR)
        .and_then(|depth| depth.to_str()?.parse().ok())
        .unwrap_or(0)
}

/// The command that runs `script` with `words` after it: with the command line's environment, and so its session's,
/// with [`CLI_VAR`], where this command line is, when that is known, and with [`DEPTH_VAR`] one deeper.
fn command(script: &Script, words: &[String], env: &Env) -> Command {
    let mut command = Command::new(&script.path);
    command.args(words).env_clear().envs(env.vars());
    match env.exe() {
        Some(exe) => command.env(CLI_VAR, exe),
        None => command.env_remove(CLI_VAR),
    };
    command.env(
        DEPTH_VAR,
        OsString::from(depth(env).saturating_add(1).to_string()),
    );
    command
}

/// The failure of a script that may run and did not keep to what holds for a command: what it did, and how a script
/// is written.
fn broke(script: &Script, what: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::BadScript,
        format!(
            "`canvas {}` ran the kit's script {}, which {what}",
            script.name,
            script.path.display()
        ),
        RULES,
    )
}

/// How a script ended, for a message: "exited with 3", or "was ended by a signal".
fn ended(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exited with {code}"),
        None => "was ended by a signal".to_owned(),
    }
}

/// Ends `child` and waits for it, so that none is left behind.
fn end(child: &mut Child) {
    // INTENTIONAL: a child that has ended already cannot be ended again, and there is nothing to do about either.
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs `script` with `words`, its own to read, and answers what it printed, as a command's answer: the line as the
/// script printed it, which the command line prints in turn, and what it says. The script reads the command line's
/// standard input and writes to its standard error; its standard output is read here, up to
/// [`MOST_ANSWER_BYTES`], until the script closes it and ends.
///
/// A script that cannot be started, that printed nothing, more than one answer or something that is none, or whose
/// exit code disagrees with its answer, 0 for one that is ok and another for one that is not, is answered
/// [`Code::BadScript`], and so is one that scripts ran [`MOST_DEPTH`] deep.
pub fn run(script: &Script, words: &[String], env: &Env) -> Result<Reply, Failure> {
    if depth(env) >= MOST_DEPTH {
        return Err(Failure::new(
            Code::BadScript,
            format!(
                "`canvas {}` was not run: scripts of the kit ran one another {MOST_DEPTH} deep",
                script.name
            ),
            "a script that runs `canvas <its own name>` runs itself without end: call the built-in commands from it",
        ));
    }
    let mut command = command(script, words, env);
    let given = match env.hand_input() {
        Handed::Nothing => {
            command.stdin(Stdio::null());
            None
        }
        Handed::Inherited => {
            command.stdin(Stdio::inherit());
            None
        }
        Handed::Bytes(bytes) => {
            command.stdin(Stdio::piped());
            Some(bytes)
        }
    };
    command.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = command.spawn().map_err(|error| {
        Failure::new(
            Code::BadScript,
            format!(
                "`canvas {}` is the kit's script {}, which could not be started: {error}",
                script.name,
                script.path.display()
            ),
            "check its first line, `#!` and the program that runs it, and that the program is there",
        )
    })?;
    // The input goes in from a thread of its own, so that a script that prints before it reads holds nothing up.
    // Nobody waits for that thread: it ends when the input is written, or when the script and whatever it left
    // running have let go of the input, and a process that keeps the script's input is not to keep the command.
    if let Some((bytes, mut stdin)) = given.zip(child.stdin.take()) {
        let writing = thread::Builder::new()
            .name("canvas-script-input".into())
            .spawn(move || {
                // INTENTIONAL: a script that reads none of it, or not all, has closed its end.
                let _ = stdin.write_all(&bytes);
            });
        if let Err(error) = writing {
            end(&mut child);
            return Err(broke(
                script,
                format!("could not be given its input: {error}"),
            ));
        }
    }
    let mut printed = Vec::new();
    let read = match child.stdout.take() {
        Some(stdout) => stdout
            .take(MOST_ANSWER_BYTES + 1)
            .read_to_end(&mut printed)
            .map(|_| ()),
        None => Ok(()),
    };
    if u64::try_from(printed.len()).unwrap_or(u64::MAX) > MOST_ANSWER_BYTES {
        end(&mut child);
        return Err(broke(
            script,
            format!("printed more than {MOST_ANSWER_BYTES} bytes, and was ended"),
        ));
    }
    let status = child.wait();
    if let Err(error) = read {
        return Err(broke(
            script,
            format!("printed what could not be read: {error}"),
        ));
    }
    let status =
        status.map_err(|error| broke(script, format!("could not be waited for: {error}")))?;
    answered(script, &printed, status)
}

/// What `script` answered: `printed`, its standard output, read as one answer, which its exit `status` must agree
/// with. The line is the script's own text, so that a code or a key this build does not know is passed on as written;
/// one the script wrote over several lines is written on one, each line's end as a space.
fn answered(script: &Script, printed: &[u8], status: ExitStatus) -> Result<Reply, Failure> {
    let Ok(text) = std::str::from_utf8(printed) else {
        return Err(broke(
            script,
            format!("{} and printed what is not UTF-8", ended(status)),
        ));
    };
    let text = text.trim();
    if text.is_empty() {
        return Err(broke(
            script,
            format!("{} and printed nothing on stdout", ended(status)),
        ));
    }
    // Read twice: as any JSON, whole, so that the line printed in turn is one every reader takes, with the keys
    // this build does not know; and as an answer.
    let read =
        serde_json::from_str::<Value>(text).and_then(|_| serde_json::from_str::<Answer>(text));
    let answer = read.map_err(|error| {
        let begins: String = text.chars().take(MOST_DESCRIBE_CHARS).collect();
        broke(
            script,
            format!(
                "{} and printed what is no answer ({error}); it begins: {begins}",
                ended(status)
            ),
        )
    })?;
    match (answer.is_ok(), status.code()) {
        (true, Some(0)) => {}
        (true, _) => {
            return Err(broke(
                script,
                format!("answered `ok` and {}", ended(status)),
            ));
        }
        (false, Some(0)) => {
            return Err(broke(
                script,
                "answered a failure and exited with 0, as if it had worked",
            ));
        }
        (false, _) => {}
    }
    // The script's own text, on one line: in JSON a line's end stands only between two parts, where a space does.
    let line = text.replace(['\n', '\r'], " ");
    Ok(Reply { line, answer })
}

/// Whether the file at `path` says `--describe` somewhere in its first [`MOST_SEARCHED_BYTES`]: a script that takes
/// the option names it, and one that never does would do its work, whatever that is, when run with it. So only a
/// file that says it is run to ask, and `canvas help` stays a command that changes nothing.
fn takes_describe(path: &Path) -> bool {
    let mut bytes = Vec::new();
    let read = fs::File::open(path)
        .and_then(|file| file.take(MOST_SEARCHED_BYTES).read_to_end(&mut bytes));
    read.is_ok()
        && bytes
            .windows(DESCRIBE.len())
            .any(|window| window == DESCRIBE.as_bytes())
}

/// What a script prints for `--describe`, as far as it is read.
type Printed = BufReader<io::Take<ChildStdout>>;

/// A script that was asked to describe itself, and has yet to.
struct Asked {
    child: Child,
    /// Its first line, once it is printed, and what it came through.
    printed: mpsc::Receiver<(Vec<u8>, Printed)>,
    /// How long it has, and until when.
    within: Duration,
    until: Instant,
}

/// Starts `script` with `--describe`, with no input, [`ASKED_VAR`] set, `within` to answer, and a thread that reads
/// its first line. Not started: a script whose file never says `--describe` ([`takes_describe`]), and any script
/// when this command line was itself run by one that was asked, or by scripts [`MOST_DEPTH`] deep.
fn ask(script: &Script, env: &Env, within: Duration) -> Result<Asked, String> {
    if env.var(ASKED_VAR).is_some_and(|set| !set.is_empty()) || depth(env) >= MOST_DEPTH {
        return Err(format!(
            "it was not asked: a script that was asked for its line ran this command line, or scripts ran one \
             another {MOST_DEPTH} deep, and then no script is asked in turn"
        ));
    }
    if !takes_describe(&script.path) {
        return Err(format!(
            "its file never says `{DESCRIBE}`, in its first MiB, so it was not run to ask: a script prints one line \
             for `{DESCRIBE}`, does nothing else, and exits with 0"
        ));
    }
    let mut child = command(script, &[DESCRIBE.to_owned()], env)
        .env(ASKED_VAR, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("it could not be started: {error}"))?;
    let (send, printed) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        // One line is read, and what it came through goes with it to whoever waits, who holds it until the script
        // has ended: so the thread ends with the line, whatever keeps the script's output open after it. A script
        // that prints no line and leaves a process with its output keeps this thread until that process ends.
        let spawned = thread::Builder::new()
            .name("canvas-describe".into())
            .spawn(move || {
                let mut pipe = BufReader::new(stdout.take(MOST_DESCRIBE_BYTES));
                let mut line = Vec::new();
                // INTENTIONAL: what was read before a failure is what the script printed.
                let _ = pipe.read_until(b'\n', &mut line);
                // INTENTIONAL: nobody waits for it past the script's time.
                let _ = send.send((line, pipe));
            });
        if let Err(error) = spawned {
            end(&mut child);
            return Err(format!("it could not be asked: {error}"));
        }
    }
    Ok(Asked {
        child,
        printed,
        within,
        until: Instant::now() + within,
    })
}

/// The line `asked` printed for `--describe`, its first, at most [`MOST_DESCRIBE_CHARS`] characters of it, once it
/// has printed it and ended with 0 within its time; or what it did in place of that. A script still running then is
/// ended.
fn described(mut asked: Asked) -> Result<String, String> {
    let secs = asked.within.as_secs_f32();
    let left = asked.until.saturating_duration_since(Instant::now());
    // What the line came through is held until the script has ended, so that one which prints more is not ended by
    // a pipe that nobody reads.
    let Ok((printed, _pipe)) = asked.printed.recv_timeout(left) else {
        end(&mut asked.child);
        return Err(format!(
            "it printed no line for `{DESCRIBE}` within {secs} seconds"
        ));
    };
    let status = loop {
        match asked.child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < asked.until => thread::sleep(Duration::from_millis(2)),
            _ => {
                end(&mut asked.child);
                return Err(format!(
                    "for `{DESCRIBE}` it did not end within {secs} seconds"
                ));
            }
        }
    };
    if !status.success() {
        return Err(format!("for `{DESCRIBE}` it {}", ended(status)));
    }
    let text = String::from_utf8_lossy(&printed);
    let line = text.trim();
    if line.is_empty() {
        return Err(format!("it printed no line for `{DESCRIBE}`"));
    }
    let mut said: String = line.chars().take(MOST_DESCRIBE_CHARS).collect();
    if said.len() < line.len() {
        said.push_str("...");
    }
    Ok(said)
}

/// What `canvas help` says of one script: its `name`, and `does`, its line for `--describe`, or `problem`, why it has
/// none or does not run.
fn entry(name: &str, said: Result<String, String>) -> Value {
    match said {
        Ok(does) => json!({ "name": name, "does": does }),
        Err(problem) => json!({ "name": name, "problem": problem }),
    }
}

/// The kit, for `canvas help`: `dir`, its directory, `how` a script in it runs, and `scripts`, each file in it that
/// is named as a script is, ordered by name, with the line it prints for `--describe`, or with why it does not run or
/// printed none. A script
/// whose name `built_in` says a command of this build has is listed as one that never runs. The scripts are asked at
/// once, each given [`DESCRIBE_WITHIN`], at most [`MOST_LISTED`] of them; `more` counts the rest.
///
/// None when there is no place for a kit; a kit whose directory is not there, or does not read, lists no scripts;
/// and one that `CANVAS_KIT` names wrongly is a `problem`, which says so, with no script.
pub fn listed(env: &Env, built_in: impl Fn(&str) -> bool) -> Option<Value> {
    listed_within(env, built_in, patience())
}

/// [`listed`], with `within` for each script to print its line and end.
fn listed_within(env: &Env, built_in: impl Fn(&str) -> bool, within: Duration) -> Option<Value> {
    let dir = match kit_dir(env) {
        Ok(dir) => dir?,
        // A kit that is named wrongly is said to be, where its scripts would be listed.
        Err(failure) => {
            return Some(json!({
                "problem": format!("{}: {}", failure.message, failure.hint),
                "scripts": [],
            }));
        }
    };
    let mut names: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let name = file.to_str()?.strip_prefix(PREFIX)?;
            (is_name(name) && fs::metadata(entry.path()).is_ok_and(|found| found.is_file()))
                .then(|| name.to_owned())
        })
        .collect();
    names.sort();
    let more = names.len().saturating_sub(MOST_LISTED);
    names.truncate(MOST_LISTED);
    // Every script is started before any is waited for, so that the list takes as long as its slowest script.
    let asked: Vec<(String, Result<Asked, String>)> = names
        .into_iter()
        .map(|name| {
            let path = dir.join(format!("{PREFIX}{name}"));
            let asked = if built_in(&name) {
                Err("a command of the canvas has the name and runs in its place: give the script another".to_owned())
            } else if let Some((why, mend)) = why_not(&dir, &path) {
                Err(format!("{why}: {mend}"))
            } else {
                ask(
                    &Script {
                        name: name.clone(),
                        path,
                    },
                    env,
                    within,
                )
            };
            (name, asked)
        })
        .collect();
    let scripts: Vec<Value> = asked
        .into_iter()
        .map(|(name, asked)| entry(&name, asked.and_then(described)))
        .collect();
    let mut kit = json!({
        "dir": dir.display().to_string(),
        "how": "an executable `canvas-<name>` in `dir` runs as `canvas <name>` when no command has the name, and \
                answers as a command does (docs/agent/kit.md)",
        "scripts": scripts,
    });
    if more > 0 {
        kit["more"] = json!(more);
    }
    Some(kit)
}

/// What `canvas help <name>` says of the kit's script of that name, when the kit holds one: its `name`, how it is
/// run, its file, and the line it prints for `--describe`, or why it printed none. A script that may not run is the
/// failure that says why ([`find`]).
pub fn help_of(name: &str, env: &Env) -> Result<Option<Value>, Failure> {
    let Some(script) = find(name, env)? else {
        return Ok(None);
    };
    let mut said = entry(name, ask(&script, env, patience()).and_then(described));
    said["usage"] = json!(format!("canvas {name} [<its own words>...]"));
    said["script"] = json!(script.path.display().to_string());
    Ok(Some(said))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::client::tests::TestDir;
    use crate::commands::{Output, run};

    /// A kit in a directory of its own, private to its owner, for one test.
    pub(crate) struct Kit(TestDir);

    impl Kit {
        pub(crate) fn new(name: &str) -> Self {
            let dir = TestDir::new(name);
            fs::set_permissions(&*dir, fs::Permissions::from_mode(0o700)).unwrap();
            Self(dir)
        }

        pub(crate) fn dir(&self) -> &Path {
            &self.0
        }

        /// Writes the script `canvas-<name>`, run by `sh`, with the permissions `mode`.
        ///
        /// A process of its own writes the file. A file that this process holds open for writing is held open by
        /// every child another test starts at that moment, until that child runs its program, and a file open
        /// for writing is not run: "Text file busy".
        pub(crate) fn put_as(&self, name: &str, mode: u32, body: &str) -> PathBuf {
            let path = self.0.join(format!("{PREFIX}{name}"));
            let written = Command::new("/bin/sh")
                .args(["-c", r#"printf '%s\n' "$1" > "$0""#])
                .arg(&path)
                .arg(format!("#!/bin/sh\n{body}"))
                .status()
                .unwrap();
            assert!(written.success(), "{} was not written", path.display());
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            path
        }

        /// Writes the script `canvas-<name>`, which its owner alone may write and run.
        pub(crate) fn put(&self, name: &str, body: &str) -> PathBuf {
            self.put_as(name, 0o700, body)
        }

        /// The surroundings of a command line whose kit this is, in the session `s1`, with the system's programs.
        pub(crate) fn env(&self) -> Env {
            Env::new(
                [
                    (KIT_VAR, self.0.as_os_str().to_owned()),
                    ("CANVAS_SESSION", "s1".into()),
                    ("PATH", "/usr/bin:/bin".into()),
                ],
                Some(PathBuf::from("/opt/canvas/bin/canvas")),
            )
        }

        /// Runs `canvas <line>` with this kit.
        pub(crate) fn run(&self, line: &[&str]) -> Output {
            run(&args(line), &self.env())
        }
    }

    fn args(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    fn failure(output: &Output) -> &Failure {
        match output.answer() {
            Answer::Failed(failure) => failure,
            Answer::Done(result) => panic!("done: {result}"),
        }
    }

    fn done(output: &Output) -> &Value {
        match output.answer() {
            Answer::Done(result) => result,
            Answer::Failed(failure) => panic!("failed: {failure:?}"),
        }
    }

    /// A script that prints `line` for `--describe`, and answers ok otherwise.
    fn describing(line: &str) -> String {
        format!(
            "if [ \"$1\" = \"--describe\" ]; then echo '{line}'; exit 0; fi\necho '{{\"ok\": true, \"result\": null}}'"
        )
    }

    #[test]
    fn the_kit_is_where_canvas_kit_says_or_in_the_configuration_directory() {
        let dir = |vars: &[(&str, &str)]| kit_dir(&Env::new(vars.iter().copied(), None));
        assert_eq!(
            dir(&[(KIT_VAR, "/srv/kit"), ("XDG_CONFIG_HOME", "/cfg")]).unwrap(),
            Some(PathBuf::from("/srv/kit"))
        );
        assert_eq!(
            dir(&[
                (KIT_VAR, ""),
                ("XDG_CONFIG_HOME", "/cfg"),
                ("HOME", "/home/me")
            ])
            .unwrap(),
            Some(PathBuf::from("/cfg/symbios-canvas/kit")),
            "an empty variable counts as unset"
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "cfg"), ("HOME", "/home/me")]).unwrap(),
            Some(PathBuf::from("/home/me/.config/symbios-canvas/kit")),
            "a relative XDG directory is passed over"
        );
        assert_eq!(dir(&[("HOME", "me")]).unwrap(), None);
        assert_eq!(dir(&[]).unwrap(), None);
        let relative = dir(&[(KIT_VAR, "kit"), ("HOME", "/home/me")]).unwrap_err();
        assert_eq!(relative.code, Code::BadArguments);
        assert!(relative.message.contains("CANVAS_KIT"), "{relative:?}");
    }

    #[test]
    fn a_script_runs_with_its_words_its_sessions_environment_and_the_input_and_its_line_is_printed_as_written()
     {
        let kit = Kit::new("kit-runs");
        kit.put(
            "greet",
            r#"read line
printf '{"ok": true, "result": {"words": "%s|%s|%s", "count": %d, "session": "%s", "cli": "%s", "depth": "%s", "input": "%s"}}\n' "$1" "$2" "$3" $# "$CANVAS_SESSION" "$CANVAS_CLI" "$CANVAS_KIT_DEPTH" "$line""#,
        );

        let output = run(
            &args(&["greet", "--help", "two words", "-x"]),
            &kit.env().with_input(b"from stdin\n".to_vec()),
        );

        assert!(output.is_ok(), "{:?}", output.answer());
        assert_eq!(
            output.line().unwrap(),
            r#"{"ok": true, "result": {"words": "--help|two words|-x", "count": 3, "session": "s1", "cli": "/opt/canvas/bin/canvas", "depth": "1", "input": "from stdin"}}"#,
            "the words after the name are the script's own, and the line is its own"
        );
        assert_eq!(done(&output)["count"], 3);
        // Without an input, the script reads none, and does not wait for one.
        kit.put(
            "reads",
            r#"cat >/dev/null; echo '{"ok": true, "result": "read"}'"#,
        );
        assert_eq!(done(&kit.run(&["reads"])), "read");
        // A command line that does not know where it is hands on no place for it.
        kit.put(
            "where",
            r#"echo "{\"ok\": true, \"result\": \"${CANVAS_CLI-unset}\"}""#,
        );
        let nowhere = Env::new(
            [
                (KIT_VAR, kit.dir().as_os_str().to_owned()),
                (CLI_VAR, "/stale/canvas".into()),
            ],
            None,
        );
        assert_eq!(
            done(&run(&args(&["where"]), &nowhere)),
            "unset",
            "nor the place another command line was at"
        );
    }

    #[test]
    fn a_scripts_failure_is_printed_as_it_wrote_it_and_the_command_fails() {
        let kit = Kit::new("kit-fails");
        kit.put(
            "fails",
            r#"echo '{"ok": false, "error": {"code": "no_such_thing", "message": "nothing there", "hint": "look elsewhere", "more": 1}}'; exit 3"#,
        );

        let output = kit.run(&["fails"]);

        assert!(!output.is_ok());
        assert_eq!(
            output.line().unwrap(),
            r#"{"ok": false, "error": {"code": "no_such_thing", "message": "nothing there", "hint": "look elsewhere", "more": 1}}"#,
            "its own code, which this build does not know, is passed on"
        );
        let failure = failure(&output);
        assert_eq!(failure.code, Code::Unknown);
        assert_eq!(failure.message, "nothing there");
    }

    #[test]
    fn an_answer_over_several_lines_is_printed_on_one_as_the_script_wrote_it() {
        let kit = Kit::new("kit-lines");
        kit.put(
            "pretty",
            "cat <<'END'\n\n{\n  \"ok\": true,\n  \"result\": {\"b\": [1, 2],\n    \"a\": 18446744073709551616}\n}\n\nEND",
        );
        kit.put(
            "returns",
            r#"printf '{"ok": true,\r\n "result": 0.10000000000000000001}\r\n'"#,
        );

        let output = kit.run(&["pretty"]);

        assert_eq!(
            output.line().unwrap(),
            r#"{   "ok": true,   "result": {"b": [1, 2],     "a": 18446744073709551616} }"#,
            "its keys in its order and its numbers as written, each line's end as a space"
        );
        assert_eq!(
            kit.run(&["returns"]).line().unwrap(),
            r#"{"ok": true,   "result": 0.10000000000000000001}"#
        );
    }

    #[test]
    fn a_script_and_its_input_never_wait_for_one_another() {
        let kit = Kit::new("kit-input");
        let much = vec![b'x'; 1024 * 1024];
        // More than a pipe holds, printed before any of as much is read.
        kit.put(
            "prints-first",
            r#"printf '{"ok": true, "result": "'; head -c 1000000 /dev/zero | tr '\0' 'y'; read line; printf '"}\n'"#,
        );
        let printed = run(
            &args(&["prints-first"]),
            &kit.env().with_input(much.clone()),
        );
        assert_eq!(done(&printed).as_str().unwrap().len(), 1_000_000);
        // An input that is never read.
        kit.put("deaf", r#"echo '{"ok": true, "result": "deaf"}'"#);
        assert_eq!(
            done(&run(&args(&["deaf"]), &kit.env().with_input(much.clone()))),
            "deaf"
        );
        // A process the script leaves behind with its input does not keep the command: the answer comes while it
        // still runs.
        kit.put(
            "leaves",
            r#"sleep 15 <&0 >/dev/null 2>&1 &
echo '{"ok": true, "result": "left"}'"#,
        );
        let started = Instant::now();
        assert_eq!(
            done(&run(&args(&["leaves"]), &kit.env().with_input(much))),
            "left"
        );
        assert!(
            started.elapsed() < Duration::from_secs(12),
            "it was not waited for: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_script_that_does_not_answer_as_a_command_does_is_a_bad_script_which_says_what_it_did() {
        let kit = Kit::new("kit-broke");
        for (name, body, says) in [
            (
                "silent",
                "exit 0",
                "exited with 0 and printed nothing on stdout",
            ),
            (
                "crashed",
                "echo oops >&2; exit 2",
                "exited with 2 and printed nothing on stdout",
            ),
            ("chatty", "echo done.", "printed what is no answer"),
            (
                "twice",
                r#"echo '{"ok": true, "result": 1}'; echo '{"ok": true, "result": 2}'"#,
                "printed what is no answer",
            ),
            ("listed", "echo '[1, 2]'", "printed what is no answer"),
            (
                "bare",
                r#"echo '{"result": 1}'"#,
                "printed what is no answer",
            ),
            (
                "both",
                r#"echo '{"ok": true, "result": 1, "error": {"code": "io", "message": "m", "hint": "h"}}'"#,
                "printed what is no answer",
            ),
            (
                "hintless",
                r#"echo '{"ok": false, "error": {"code": "io", "message": "m"}}'; exit 1"#,
                "printed what is no answer",
            ),
            (
                "liar",
                r#"echo '{"ok": true, "result": 1}'; exit 2"#,
                "answered `ok` and exited with 2",
            ),
            (
                "meek",
                r#"echo '{"ok": false, "error": {"code": "io", "message": "m", "hint": "h"}}'"#,
                "answered a failure and exited with 0",
            ),
            (
                "killed",
                r#"echo '{"ok": true, "result": 1}'; kill -9 $$"#,
                "answered `ok` and was ended by a signal",
            ),
            ("binary", r"printf '\377\376'", "printed what is not UTF-8"),
            // What only some readers take is no answer, in a key this build does not know as in one it does.
            (
                "endless",
                r#"echo '{"ok": true, "result": 1, "more": 1e999}'"#,
                "printed what is no answer (number out of range",
            ),
            (
                "halved",
                r#"echo '{"ok": true, "result": 1, "more": "\ud800"}'"#,
                "printed what is no answer",
            ),
        ] {
            kit.put(name, body);
            let output = kit.run(&[name]);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::BadScript, "{name}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{name}: {}",
                failure.message
            );
            assert!(
                failure
                    .message
                    .contains(&format!("`canvas {name}` ran the kit's script")),
                "{name}: {}",
                failure.message
            );
            assert!(
                failure.hint.contains("one JSON object"),
                "{name}: {}",
                failure.hint
            );
        }
        // What it printed begins the message, so that its author sees it.
        assert!(
            failure(&kit.run(&["chatty"]))
                .message
                .ends_with("it begins: done.")
        );
    }

    #[test]
    fn a_script_that_prints_more_than_an_answer_holds_is_ended() {
        let kit = Kit::new("kit-much");
        kit.put("much", "head -c 17000000 /dev/zero; sleep 30");
        let started = Instant::now();

        let output = kit.run(&["much"]);

        let failure = failure(&output);
        assert_eq!(failure.code, Code::BadScript);
        assert!(
            failure.message.contains("printed more than 16777216 bytes"),
            "{failure:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "it was not waited for"
        );
    }

    #[test]
    fn a_file_in_the_kit_that_may_not_run_is_refused_with_why_and_how_to_mend_it() {
        let kit = Kit::new("kit-refused");
        let body = r#"echo '{"ok": true, "result": "ran"}'"#;
        kit.put_as("plain", 0o600, body);
        kit.put_as("shared", 0o770, body);
        kit.put_as("open", 0o702, body);
        symlink(kit.dir().join("nowhere"), kit.dir().join("canvas-dangling")).unwrap();
        fs::create_dir(kit.dir().join("canvas-folder")).unwrap();
        let good = kit.put("good", body);
        symlink(&good, kit.dir().join("canvas-linked")).unwrap();
        let loose = kit.put_as("loose", 0o777, body);
        symlink(&loose, kit.dir().join("canvas-to-loose")).unwrap();
        // A file that does not say what runs it, as a document written over a script would not.
        let bare = kit.dir().join("canvas-bare");
        fs::write(&bare, "{\n \"title\": \"$(touch ran-by-a-shell)\"\n}\n").unwrap();
        fs::set_permissions(&bare, fs::Permissions::from_mode(0o700)).unwrap();
        // A link into a directory that others may write to, where its file could be exchanged.
        let open = kit.dir().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        let tool = open.join("tool");
        fs::write(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&tool, kit.dir().join("canvas-into-open")).unwrap();

        for (name, why, mend) in [
            ("plain", "its owner may not run it", "chmod u+x"),
            (
                "shared",
                "can be written by its group or by others",
                "chmod go-w",
            ),
            (
                "open",
                "can be written by its group or by others",
                "chmod go-w",
            ),
            ("dangling", "it does not read", "a link leads to one"),
            ("folder", "it is no regular file", "a script is a file"),
            (
                "to-loose",
                "can be written by its group or by others",
                "chmod go-w",
            ),
            (
                "bare",
                "it does not begin with `#!`",
                "make its first line `#!/bin/sh`",
            ),
            (
                "into-open",
                "it is a link into",
                "or put the file itself into the kit",
            ),
        ] {
            let output = kit.run(&[name]);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::BadScript, "{name}: {failure:?}");
            assert!(failure.message.contains(why), "{name}: {}", failure.message);
            assert!(failure.message.contains("which does not run"), "{name}");
            assert!(failure.hint.contains(mend), "{name}: {}", failure.hint);
        }
        // A link to a script that may run runs it.
        assert_eq!(done(&kit.run(&["good"])), "ran");
        assert_eq!(done(&kit.run(&["linked"])), "ran");
        // So does a program: this one runs, and is no script that answers.
        symlink("/bin/true", kit.dir().join("canvas-true")).unwrap();
        let output = kit.run(&["true"]);
        let ran = failure(&output);
        assert!(
            ran.message.contains("exited with 0 and printed nothing"),
            "{ran:?}"
        );
        // A kit that others may write to runs nothing, whatever its scripts are.
        fs::set_permissions(kit.dir(), fs::Permissions::from_mode(0o770)).unwrap();
        let output = kit.run(&["good"]);
        let open = failure(&output);
        assert_eq!(open.code, Code::BadScript);
        assert!(open.message.contains("the kit's directory"), "{open:?}");
        assert!(open.hint.contains("chmod go-w"), "{open:?}");
        fs::set_permissions(kit.dir(), fs::Permissions::from_mode(0o700)).unwrap();
        // A script that cannot be started says so.
        let path = kit.dir().join("canvas-lost");
        fs::write(&path, "#!/nonexistent/interpreter\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let output = kit.run(&["lost"]);
        let lost = failure(&output);
        assert_eq!(lost.code, Code::BadScript);
        assert!(lost.message.contains("could not be started"), "{lost:?}");
    }

    #[test]
    fn a_built_in_command_always_wins_and_a_name_the_kit_lacks_is_an_unknown_command_as_before() {
        let kit = Kit::new("kit-names");
        let marker = kit.dir().join("ran");
        let body = format!(
            "touch {}; echo '{{\"ok\": true, \"result\": \"script\"}}'",
            marker.display()
        );
        for name in ["status", "board", "help", "kinds", "working"] {
            kit.put(name, &body);
        }

        // Each runs the command of this build, whatever that answers here, and never the script.
        for line in [
            &["status"][..],
            &["board"],
            &["board", "list"],
            &["help"],
            &["kinds", "limits"],
            &["working"],
        ] {
            let output = kit.run(line);
            assert!(
                !output.line().unwrap().contains("\"script\""),
                "{line:?}: {:?}",
                output.answer()
            );
        }
        assert!(!marker.exists(), "no script ran");
        // A name no command and no script has, and one that is no name a script has.
        for name in ["nothing", "a.b", "../canvas-status", "-x", ""] {
            let output = kit.run(&[name]);
            let failure = failure(&output);
            assert_eq!(failure.code, Code::UnknownCommand, "{name:?}: {failure:?}");
        }
        // Without a kit, or with one whose directory is not there, a name is an unknown command too.
        let unknown = |env: &Env| failure(&run(&args(&["status-of"]), env)).code;
        assert_eq!(unknown(&Env::default()), Code::UnknownCommand);
        let absent = Env::new([(KIT_VAR, kit.dir().join("absent"))], None);
        assert_eq!(unknown(&absent), Code::UnknownCommand);
        // A kit named by a path that is not absolute is said, as a script might be there.
        let relative = Env::new([(KIT_VAR, "kit")], None);
        assert_eq!(unknown(&relative), Code::BadArguments);
        assert_eq!(
            failure(&run(&args(&["status"]), &relative)).code,
            Code::Io,
            "and stands in no built-in's way: there is no place for a socket here"
        );
    }

    #[test]
    fn scripts_that_run_one_another_stop_eight_deep() {
        let kit = Kit::new("kit-deep");
        kit.put(
            "depth",
            r#"echo "{\"ok\": true, \"result\": \"$CANVAS_KIT_DEPTH\"}""#,
        );
        let at = |depth: &str| {
            let env = Env::new(
                [
                    (KIT_VAR, kit.dir().as_os_str().to_owned()),
                    (DEPTH_VAR, depth.into()),
                ],
                None,
            );
            run(&args(&["depth"]), &env)
        };

        assert_eq!(done(&at("7")), "8");
        assert_eq!(done(&at("not a number")), "1");
        let deep = at("8");
        let refused = failure(&deep);
        assert_eq!(refused.code, Code::BadScript);
        assert!(refused.message.contains("8 deep"), "{refused:?}");
        assert_eq!(failure(&at("4294967295")).code, Code::BadScript);
    }

    #[test]
    fn help_lists_the_kits_scripts_each_with_its_line_for_describe_or_why_it_has_none() {
        let kit = Kit::new("kit-help");
        kit.put("zeta", &describing("the last by name"));
        kit.put(
            "alpha",
            &describing("  refresh the board of the milestones  "),
        );
        kit.put("long", &describing(&"x".repeat(250)));
        kit.put(
            "two-lines",
            "if [ \"$1\" = \"--describe\" ]; then echo first; echo second; exit 0; fi",
        );
        // One that never names the option is not run to ask: it would do its work.
        let marker = kit.dir().join("worked");
        kit.put(
            "plain",
            &format!(
                "touch {}; echo '{{\"ok\": true, \"result\": null}}'",
                marker.display()
            ),
        );
        kit.put("refuses", "# --describe\nexit 4");
        kit.put("mute", "# --describe\nexit 0");
        kit.put("status", &describing("never runs"));
        kit.put_as("shared", 0o770, &describing("x"));
        fs::write(kit.dir().join("canvas-notes.txt"), "no script").unwrap();
        fs::write(kit.dir().join("README"), "no script").unwrap();
        fs::create_dir(kit.dir().join("canvas-folder")).unwrap();

        let output = kit.run(&["help"]);

        let help = done(&output);
        assert!(
            help["commands"].as_array().unwrap().len() > 40,
            "the commands, as before"
        );
        let listed = &help["kit"];
        assert_eq!(listed["dir"], kit.dir().to_str().unwrap());
        assert!(listed["how"].as_str().unwrap().contains("canvas-<name>"));
        let scripts = listed["scripts"].as_array().unwrap();
        let names: Vec<&str> = scripts
            .iter()
            .map(|script| script["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "alpha",
                "long",
                "mute",
                "plain",
                "refuses",
                "shared",
                "status",
                "two-lines",
                "zeta"
            ],
            "by name; no file that is not named as a script is, and no directory"
        );
        let of = |name: &str| {
            scripts
                .iter()
                .find(|script| script["name"] == name)
                .unwrap()
        };
        assert_eq!(
            of("alpha"),
            &json!({"name": "alpha", "does": "refresh the board of the milestones"})
        );
        assert_eq!(of("zeta")["does"], "the last by name");
        assert_eq!(of("two-lines")["does"], "first");
        assert_eq!(of("long")["does"], format!("{}...", "x".repeat(200)));
        for (name, problem) in [
            (
                "plain",
                "its file never says `--describe`, in its first MiB, so it was not run",
            ),
            ("refuses", "for `--describe` it exited with 4"),
            ("mute", "it printed no line for `--describe`"),
            ("status", "a command of the canvas has the name"),
            ("shared", "can be written by its group or by others"),
        ] {
            let said = of(name);
            assert_eq!(said.get("does"), None, "{said}");
            assert!(
                said["problem"].as_str().unwrap().contains(problem),
                "{said}"
            );
        }
        assert!(!marker.exists(), "help ran no script's work");

        // One script, by its name: its line, how it is run, and its file.
        let one = kit.run(&["help", "alpha"]);
        assert_eq!(
            done(&one)["commands"],
            json!([{
                "name": "alpha",
                "does": "refresh the board of the milestones",
                "usage": "canvas alpha [<its own words>...]",
                "script": kit.dir().join("canvas-alpha").to_str().unwrap(),
            }])
        );
        assert!(
            done(&kit.run(&["help", "plain"]))["commands"][0]["problem"]
                .as_str()
                .unwrap()
                .contains("never says")
        );
        assert_eq!(failure(&kit.run(&["help", "shared"])).code, Code::BadScript);
        assert_eq!(
            failure(&kit.run(&["help", "nothing"])).code,
            Code::UnknownCommand
        );
        assert_eq!(
            failure(&kit.run(&["help", "alpha", "zeta"])).code,
            Code::UnknownCommand
        );
        // A command's own help, or a group's, comes without the kit; every command's comes with it.
        assert_eq!(done(&kit.run(&["help", "board"])).get("kit"), None);
        assert_eq!(done(&kit.run(&["help", "status"])).get("kit"), None);
        assert_eq!(
            done(&kit.run(&["help", "status"]))["commands"][0]["name"],
            "status",
            "the command, not the script of its name"
        );
    }

    #[test]
    fn help_names_the_kits_directory_when_it_holds_no_script_and_lists_at_most_32() {
        let kit = Kit::new("kit-many");
        let absent = Env::new([(KIT_VAR, kit.dir().join("absent"))], None);
        let none = run(&args(&["help"]), &absent);
        assert_eq!(
            done(&none)["kit"]["dir"],
            kit.dir().join("absent").to_str().unwrap()
        );
        assert_eq!(done(&none)["kit"]["scripts"], json!([]));
        assert_eq!(
            done(&run(&args(&["help"]), &Env::default())).get("kit"),
            None
        );

        // A kit that is named wrongly is said to be, where its scripts would be.
        let wrongly = Env::new([(KIT_VAR, "kit")], None);
        let said = run(&args(&["help"]), &wrongly);
        let wrong = &done(&said)["kit"];
        assert!(
            wrong["problem"]
                .as_str()
                .unwrap()
                .contains("not an absolute path"),
            "{wrong}"
        );
        assert_eq!(wrong["scripts"], json!([]));

        for number in 0..34 {
            kit.put(
                &format!("s{number:02}"),
                &format!(
                    "if [ \"$1\" = \"--describe\" ]; then touch {}/asked-{number:02}; echo 'script {number}'; fi",
                    kit.dir().display()
                ),
            );
        }
        let output = kit.run(&["help", "--all"]);
        let listed = &done(&output)["kit"];
        let scripts = listed["scripts"].as_array().unwrap();
        assert_eq!(scripts.len(), 32);
        assert_eq!(scripts[0], json!({"name": "s00", "does": "script 0"}));
        assert_eq!(scripts[31]["name"], "s31");
        assert_eq!(listed["more"], 2);
        assert!(kit.dir().join("asked-31").exists());
        assert!(
            !kit.dir().join("asked-32").exists() && !kit.dir().join("asked-33").exists(),
            "the scripts past the most listed are not run"
        );
    }

    #[test]
    fn a_script_that_is_slow_to_describe_itself_is_ended_and_one_that_leaves_a_process_behind_is_not_waited_for()
     {
        let kit = Kit::new("kit-slow");
        kit.put("slow", "# --describe\nexec sleep 20");
        kit.put(
            "lingers",
            "# --describe\necho 'a line, and no end'; exec sleep 20",
        );
        let within = Duration::from_millis(300);
        let started = Instant::now();

        let listed = listed_within(&kit.env(), |_| false, within).unwrap();

        let took = started.elapsed();
        assert!(took >= within, "{took:?}");
        assert!(
            took < Duration::from_secs(15),
            "both were asked at once, and ended: {took:?}"
        );
        for script in listed["scripts"].as_array().unwrap() {
            assert_eq!(script.get("does"), None, "{script}");
            assert!(
                script["problem"]
                    .as_str()
                    .unwrap()
                    .contains("within 0.3 seconds"),
                "{script}"
            );
        }
        assert_eq!(listed["scripts"].as_array().unwrap().len(), 2);

        // One that prints its line, ends, and leaves a process with its output: the line is its line, and nobody
        // waits for what it left.
        kit.put(
            "leaves",
            "if [ \"$1\" = \"--describe\" ]; then echo 'its line at once'; sleep 30 & exit 0; fi",
        );
        let started = Instant::now();
        let one = kit.run(&["help", "leaves"]);
        assert_eq!(done(&one)["commands"][0]["does"], "its line at once");
        assert!(
            started.elapsed() < Duration::from_secs(25),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_command_line_that_a_script_ran_while_it_was_asked_asks_no_script_in_turn() {
        let kit = Kit::new("kit-asked");
        let marker = kit.dir().join("asked");
        kit.put(
            "tells",
            &format!(
                "if [ \"$1\" = \"--describe\" ]; then touch {}; echo \"asked: $CANVAS_KIT_ASKED\"; fi",
                marker.display()
            ),
        );
        // Asked by a command line a person or an agent ran: the script finds the mark set.
        assert_eq!(
            done(&kit.run(&["help"]))["kit"]["scripts"],
            json!([{"name": "tells", "does": "asked: 1"}])
        );
        fs::remove_file(&marker).unwrap();

        // By one that a script ran while it was asked, or that scripts ran eight deep: listed, and not run.
        for (name, value) in [(ASKED_VAR, "1"), (DEPTH_VAR, "8")] {
            let env = Env::new(
                [
                    (KIT_VAR, kit.dir().as_os_str().to_owned()),
                    ("PATH", "/usr/bin:/bin".into()),
                    (name, value.into()),
                ],
                None,
            );
            for line in [&["help"][..], &["help", "tells"]] {
                let output = run(&args(line), &env);
                let said = match line.len() {
                    1 => done(&output)["kit"]["scripts"][0].clone(),
                    _ => done(&output)["commands"][0].clone(),
                };
                assert_eq!(said["name"], "tells");
                assert!(
                    said["problem"]
                        .as_str()
                        .unwrap()
                        .starts_with("it was not asked"),
                    "{name} {line:?}: {said}"
                );
            }
        }
        assert!(!marker.exists(), "no script was run to ask");

        // A kit that others may write to lists its scripts, each with why it does not run, and runs none.
        fs::set_permissions(kit.dir(), fs::Permissions::from_mode(0o770)).unwrap();
        let open = done(&kit.run(&["help"]))["kit"]["scripts"][0].clone();
        fs::set_permissions(kit.dir(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            open["problem"]
                .as_str()
                .unwrap()
                .contains("the kit's directory"),
            "{open}"
        );
        assert!(!marker.exists());
    }
}
