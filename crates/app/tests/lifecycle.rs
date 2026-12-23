//! The canvas's life, end to end: the command line's `start`, `status`, `stop` and `restart` against the real app,
//! run without a window (`CANVAS_HEADLESS=1`), so that a test never opens one on the desktop it runs on.
//!
//! One test looks at pixels: its canvas renders without a window (`CANVAS_HEADLESS=render`), on the GPU, or on CI on
//! Mesa's software Vulkan, and what its snapshots show is checked against what its board holds. On this machine they
//! are held against goldens too, as symbios-avatar holds its own (`docs/instruments.md` there, "Goldens"): kept in
//! `crates/app/tests/golden/`, which git ignores, and never committed (owner, 2026-12-10). Bless them on the tree as
//! it was before a change, check after, and read the numbers rather than the verdict:
//!
//! ```sh
//! CANVAS_GOLDEN=bless cargo test --offline -p symbios-canvas --test lifecycle snapshots_ -- --nocapture
//! cargo test --offline -p symbios-canvas --test lifecycle snapshots_ -- --nocapture
//! ```
//!
//! With no golden, as on a fresh clone or on CI, there is nothing to hold them against, and the test says so on
//! stderr, which `--nocapture` shows. A test that fails keeps its place, the pictures and the canvas's log in it, and
//! says where.
//!
//! Two tests measure lag (canvas #47), each the median of 20 runs held under the owner's bound: from a stand-in press
//! to its line on a watcher's stdout, and from the command line starting an apply to the frame that shows it. Each
//! prints its least, median and most on stderr; with `CANVAS_LAG_OUT` set it also appends every figure to the file
//! that names, a path from the directory the test runs in, `crates/app`, unless absolute; with `CI` set it holds them
//! to no bound:
//!
//! ```sh
//! CANVAS_LAG_OUT="$PWD/exports/lag.txt" cargo test --offline -p symbios-canvas --test lifecycle lag_ -- --nocapture
//! ```

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use symbios_canvas_cli::{Env, Output, client, run, run_to};
use symbios_canvas_protocol::{
    Answer, Call, Code, ContentHash, Id, PROTOCOL_VERSION, Request, describe, lock_holder,
    lock_path,
};

/// The app this package builds.
const APP: &str = env!("CARGO_BIN_EXE_symbios-canvas");

/// A test's own place: a directory for the socket, the state and the data, and the canvases it started, which are
/// ended when the test ends, passed or failed, so that none is left running.
struct Place {
    dir: PathBuf,
    pids: RefCell<Vec<u32>>,
    /// What `CANVAS_HEADLESS` says to the canvases started here: `1`, or `render` for pixels.
    headless: &'static str,
}

impl Place {
    fn new(name: &str) -> Self {
        Self::headless(name, "1")
    }

    /// A place whose canvases render without a window (`CANVAS_HEADLESS=render`), so that their snapshots can be
    /// looked at.
    fn rendering(name: &str) -> Self {
        Self::headless(name, "render")
    }

    fn headless(name: &str, headless: &'static str) -> Self {
        let dir = std::env::temp_dir().join(format!("scl-{name}-{}", std::process::id()));
        // INTENTIONAL: usually there is nothing to remove.
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            pids: RefCell::new(Vec::new()),
            headless,
        }
    }

    /// The variables of a command line, and of the canvas it starts: no window, and everything in this place, its
    /// settings file included.
    fn vars(&self) -> Vec<(&'static str, OsString)> {
        vec![
            ("CANVAS_SOCKET", self.socket().into_os_string()),
            ("CANVAS_APP", APP.into()),
            ("CANVAS_HEADLESS", self.headless.into()),
            ("XDG_STATE_HOME", self.dir.join("state").into_os_string()),
            ("XDG_DATA_HOME", self.dir.join("data").into_os_string()),
            // Each canvas reads a settings file of its own, never the person's (canvas #30).
            ("XDG_CONFIG_HOME", self.dir.join("config").into_os_string()),
            ("RUST_LOG", "info".into()),
        ]
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("c.sock")
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state").join("symbios-canvas")
    }

    /// Runs one command line here.
    fn run(&self, line: &[&str]) -> Output {
        self.run_with_input(line, b"")
    }

    /// Runs one command line here, with `input` on its stdin.
    fn run_with_input(&self, line: &[&str], input: &[u8]) -> Output {
        let args: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        run(&args, &Env::new(self.vars(), None).with_input(input))
    }

    /// The canvas's store of contents.
    fn store(&self) -> PathBuf {
        self.dir.join("data").join("symbios-canvas").join("store")
    }

    /// Notes a canvas to end when the test ends.
    fn watch(&self, pid: u32) {
        self.pids.borrow_mut().push(pid);
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // INTENTIONAL: best effort, on the way out of a test that may have failed half way.
        let _ = self.run(&["stop"]);
        for pid in self.pids.borrow().iter().filter(|pid| alive(**pid)) {
            let _ = Command::new("kill")
                .arg("-KILL")
                .arg(pid.to_string())
                .status();
        }
        if thread::panicking() {
            eprintln!(
                "the test failed; its place is kept, the canvas's log and any pictures in it: {}",
                self.dir.display()
            );
        } else {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether the process `pid` runs: there, and not a zombie waiting for this test, its parent, to collect it.
fn alive(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit(')')
            .next()
            .is_some_and(|rest| !rest.trim_start().starts_with('Z'))
    })
}

/// Whether the process `pid` ends within a few seconds. A canvas lets go of its lock a moment before its process
/// has ended, so a test that has seen the lock free waits that moment out.
fn ends(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

fn result(output: &Output) -> &Value {
    match output.answer() {
        Answer::Done(result) => result,
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

fn code(output: &Output) -> Code {
    match output.answer() {
        Answer::Failed(failure) => failure.code,
        Answer::Done(result) => panic!("done: {result}"),
    }
}

fn pid(result: &Value) -> u32 {
    result["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("no pid in {result}"))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The values of session `s1`'s board `board` after the stand-in's steps `input` ran on it: sent as a test sends
/// them, with the command line's client, as no command of the command line sends a `stand_in`.
fn stand_in(place: &Place, board: &str, input: Value) -> Value {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::StandIn {
            board: Id::new(board).unwrap(),
            input: serde_json::from_value(input).unwrap(),
            size: None,
        },
    );
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result["state"].clone(),
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

/// The failure of the stand-in's steps `input` on session `s1`'s board `board`, sent as [`stand_in`] sends them.
fn stand_in_fails(place: &Place, board: &str, input: Value) -> symbios_canvas_protocol::Failure {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::StandIn {
            board: Id::new(board).unwrap(),
            input: serde_json::from_value(input).unwrap(),
            size: None,
        },
    );
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Failed(failure) => failure,
        Answer::Done(result) => panic!("done: {result}"),
    }
}

#[test]
fn start_status_restart_and_stop_drive_the_real_canvas() {
    let place = Place::new("life");
    assert_eq!(code(&place.run(&["status"])), Code::NotRunning);

    let first = place.run(&["start"]);
    let started = result(&first);
    let first_pid = pid(started);
    place.watch(first_pid);
    assert_eq!(started["started"], true, "{started}");
    assert_eq!(started["protocol"], PROTOCOL_VERSION);
    let log = PathBuf::from(started["log"].as_str().unwrap());
    assert_eq!(log, place.state().join("canvas.log"));
    assert_eq!(mode(&log), 0o600);
    assert_eq!(mode(&place.state()), 0o700);
    assert_eq!(mode(&place.socket()), 0o600);
    assert_eq!(
        lock_holder(&lock_path(&place.socket())),
        Some(first_pid),
        "the lock names the canvas that holds it"
    );

    let again = place.run(&["start"]);
    assert_eq!(
        result(&again)["started"],
        false,
        "a second start leaves the canvas be"
    );
    assert_eq!(pid(result(&again)), first_pid);

    let status = place.run(&["status"]);
    assert_eq!(pid(result(&status)), first_pid);
    assert!(status.line().unwrap().starts_with("{\"ok\":true"));
    // A canvas without a window says so: it has no person to know of (canvas #21).
    assert_eq!(
        result(&status).get("window"),
        Some(&Value::Null),
        "{:?}",
        status.answer()
    );

    // The canvas describes itself, and a command line of its own build knows nothing it lacks: its index says so,
    // and a part of the description is had by its name (canvas #76).
    let kinds = place.run(&["kinds"]);
    let described = result(&kinds);
    assert_eq!(described["described_by"], "canvas", "{described}");
    assert_eq!(described["build"], describe::BUILD);
    assert_eq!(described["only_command_line_knows"], json!([]));
    let requests = place.run(&["kinds", "requests"]);
    // A canvas started for tests answers the stand-in as well, which a canvas with a window leaves out.
    assert_eq!(
        result(&requests)["requests"],
        json!(describe::answered_when(true))
    );

    let restarted = place.run(&["restart"]);
    let second_pid = pid(result(&restarted));
    place.watch(second_pid);
    assert_eq!(result(&restarted)["started"], true);
    assert_ne!(second_pid, first_pid);
    assert!(ends(first_pid), "the first canvas has ended");
    let previous = fs::read_to_string(place.state().join("canvas.previous.log")).unwrap();
    assert!(
        previous.contains("stopping at a client's request"),
        "{previous}"
    );
    assert!(!previous.contains('\u{1b}'), "a log has no colour codes");

    let stopped = place.run(&["stop"]);
    assert_eq!(result(&stopped), &Value::Null);
    assert!(ends(second_pid), "stop waits until the canvas has ended");
    assert!(!place.socket().exists(), "the socket goes with the canvas");
    assert_eq!(code(&place.run(&["status"])), Code::NotRunning);
    assert_eq!(code(&place.run(&["stop"])), Code::NotRunning);
}

#[test]
fn two_sessions_keep_boards_side_by_side_and_neither_changes_the_others() {
    let place = Place::new("boards");
    let first = place.run(&["start"]);
    place.watch(pid(result(&first)));
    let new = |board: &str, title: &str, session: &str| {
        place.run(&[
            "board",
            "new",
            board,
            "--title",
            title,
            "--session",
            session,
        ])
    };

    assert_eq!(result(&new("plan", "The plan", "s1"))["created"], true);
    assert_eq!(result(&new("plan", "Road layout", "s2"))["created"], true);
    assert_eq!(result(&new("notes", "Notes", "s1"))["revision"], 1);
    let renamed = new("notes", "Notes, v2", "s1");
    assert_eq!(
        (
            result(&renamed)["created"].as_bool(),
            result(&renamed)["revision"].as_u64()
        ),
        (Some(false), Some(2))
    );

    // s2 reaches only its own boards.
    let removed = place.run(&["board", "remove", "notes", "--session", "s2"]);
    assert_eq!(result(&removed)["removed"], false);
    let shown = place.run(&["board", "show", "notes", "--session", "s2"]);
    assert_eq!(code(&shown), Code::NoSuchBoard);
    assert!(
        place
            .run(&["board", "show", "notes", "--session", "s1"])
            .is_ok()
    );

    let boards = |output: &Output| -> Vec<String> {
        result(output)["boards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|board| {
                format!(
                    "{}/{} {}",
                    board["session"].as_str().unwrap(),
                    board["board"].as_str().unwrap(),
                    board["title"].as_str().unwrap()
                )
            })
            .collect()
    };
    assert_eq!(
        boards(&place.run(&["board", "list", "--session", "s1"])),
        ["s1/plan The plan", "s1/notes Notes, v2"]
    );
    assert_eq!(
        boards(&place.run(&["board", "list", "--all"])),
        [
            "s1/plan The plan",
            "s2/plan Road layout",
            "s1/notes Notes, v2"
        ]
    );
    let got = place.run(&["board", "get", "plan", "--session", "s2"]);
    assert_eq!(result(&got)["title"], "Road layout");
    assert_eq!(result(&got)["items"], Value::Array(vec![]));
    let status = place.run(&["status"]);
    assert_eq!(
        (
            result(&status)["sessions"].as_u64(),
            result(&status)["boards"].as_u64()
        ),
        (Some(2), Some(3))
    );
    let unnamed = place.run(&["board", "list"]);
    assert_eq!(code(&unnamed), Code::SessionRequired);

    // A canvas without a window draws nothing: it refuses a snapshot, says why, and no file is written.
    let picture = place.dir.join("plan.png");
    let snapshot = place.run(&[
        "snapshot",
        "plan",
        "--out",
        picture.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let Answer::Failed(refused) = snapshot.answer() else {
        panic!("a canvas without a window took a snapshot");
    };
    assert_eq!(refused.code, Code::Internal);
    assert!(
        refused.message.contains("CANVAS_HEADLESS"),
        "{}",
        refused.message
    );
    assert!(!picture.exists());

    // With --snapshot, a change that is made stands though the picture is refused: the answer says both.
    let document = place.dir.join("plan.json");
    fs::write(&document, r#"{"title": "The plan, applied"}"#).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "plan",
        "--file",
        document.to_str().unwrap(),
        "--snapshot",
        picture.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let made = result(&applied);
    assert_eq!(made["changed"], true, "{made}");
    assert_eq!(made["snapshot"]["ok"], false, "{made}");
    assert_eq!(made["snapshot"]["error"]["code"], "internal");
    assert!(
        made["snapshot"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("CANVAS_HEADLESS"),
        "{made}"
    );
    assert!(!picture.exists());
    let got = place.run(&["board", "get", "plan", "--session", "s1"]);
    assert_eq!(result(&got)["title"], "The plan, applied");
}

/// A PNG file of `width` by `height` pixels.
fn png(width: u32, height: u32) -> Vec<u8> {
    use image::ImageEncoder as _;
    let pixels = image::RgbaImage::from_pixel(width, height, image::Rgba([40, 120, 200, 255]));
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

#[test]
fn items_of_every_kind_reach_a_board_and_the_store_keeps_them_once_their_sources_are_gone() {
    let place = Place::new("items");
    place.watch(pid(result(&place.run(&["start"]))));
    let made = place.run(&[
        "board",
        "new",
        "plan",
        "--title",
        "The plan",
        "--session",
        "s1",
    ]);
    assert_eq!(result(&made)["revision"], 1);
    let figure = png(64, 48);
    let sources = place.dir.join("sources");
    fs::create_dir_all(&sources).unwrap();
    let note = sources.join("note.txt");
    let fig = sources.join("fig.png");
    let times = sources.join("times.csv");
    fs::write(&note, "the plan, as written").unwrap();
    fs::write(&fig, &figure).unwrap();
    fs::write(&times, "build,seconds\n0.26.1,48\n0.26.2,41\n").unwrap();
    let put = |item: &str, kind: &str, file: &Path, extra: &[&str]| {
        let mut line = vec![
            "item",
            "put",
            "plan",
            item,
            "--kind",
            kind,
            "--file",
            file.to_str().unwrap(),
            "--session",
            "s1",
        ];
        line.extend(extra);
        place.run(&line)
    };

    let written = [
        put("note", "text", &note, &["--caption", "as written"]),
        put(
            "fig",
            "image",
            &fig,
            &["--alt", "a blue patch", "--title", "The figure"],
        ),
        put("times", "table", &times, &[]),
        place.run_with_input(
            &[
                "item",
                "put",
                "plan",
                "doc",
                "--kind",
                "markdown",
                "--stdin",
                "--session",
                "s1",
            ],
            b"# Two ways\n\n- left\n- right",
        ),
    ];
    fs::remove_dir_all(&sources).unwrap();
    let board = place.run(&["board", "get", "plan", "--session", "s1"]);
    let broken = place.run_with_input(
        &[
            "item",
            "put",
            "plan",
            "bad",
            "--kind",
            "image",
            "--stdin",
            "--session",
            "s1",
        ],
        &figure[..figure.len() / 2],
    );
    let removed = place.run(&["item", "remove", "plan", "note", "--session", "s1"]);

    let revisions: Vec<u64> = written
        .iter()
        .map(|output| result(output)["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(revisions, [2, 3, 4, 5], "every put is a revision");
    let items = result(&board)["items"].as_array().unwrap().clone();
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| item["content"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "image", "table", "markdown"]);
    assert_eq!(items[0]["caption"], "as written");
    assert_eq!(items[1]["title"], "The figure");
    assert_eq!(
        (
            &items[1]["content"]["width"],
            &items[1]["content"]["height"],
            &items[1]["content"]["alt"]
        ),
        (
            &Value::from(64),
            &Value::from(48),
            &Value::from("a blue patch")
        )
    );
    assert_eq!(
        items[2]["content"]["columns"],
        serde_json::json!(["build", "seconds"])
    );
    assert_eq!(items[2]["content"]["rows"], 2);
    // The store keeps each content under its hash, only its owner can read it, and its sources are gone.
    let kept = |index: usize| {
        let hash = items[index]["content"]["hash"].as_str().unwrap();
        let path = place.store().join(hash);
        assert_eq!(mode(&path), 0o600, "{hash}");
        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            items[index]["content"]["size"].as_u64().unwrap()
        );
        fs::read(path).unwrap()
    };
    assert_eq!(kept(0), b"the plan, as written");
    assert_eq!(kept(1), figure);
    assert_eq!(kept(3), b"# Two ways\n\n- left\n- right");
    assert_eq!(mode(&place.store()), 0o700);
    assert_eq!(code(&broken), Code::BadContent);
    assert_eq!(
        (
            result(&removed)["removed"].as_bool(),
            result(&removed)["revision"].as_u64()
        ),
        (Some(true), Some(6))
    );
}

#[test]
fn a_content_put_once_is_named_by_its_hash_on_any_board_and_is_never_sent_again() {
    let place = Place::new("content");
    place.watch(pid(result(&place.run(&["start"]))));
    for (session, board) in [("s1", "plan"), ("s2", "roads")] {
        let made = place.run(&[
            "board",
            "new",
            board,
            "--title",
            "A board",
            "--session",
            session,
        ]);
        assert_eq!(result(&made)["revision"], 1);
    }
    let figure = png(32, 24);
    let fig = place.dir.join("fig.png");
    let times = place.dir.join("times.csv");
    fs::write(&fig, &figure).unwrap();
    fs::write(&times, "build,seconds\n0.26.2,41\n").unwrap();
    let put = |session: &str, board: &str, item: &str, kind: &str, hash: &str, extra: &[&str]| {
        let mut line = vec![
            "item",
            "put",
            board,
            item,
            "--kind",
            kind,
            "--hash",
            hash,
            "--session",
            session,
        ];
        line.extend(extra);
        place.run(&line)
    };
    let never = "0123456789abcdef0123456789abcdef";

    let image = place.run(&[
        "content",
        "put",
        "--kind",
        "image",
        "--file",
        fig.to_str().unwrap(),
    ]);
    let table = place.run(&[
        "content",
        "put",
        "--kind",
        "table",
        "--file",
        times.to_str().unwrap(),
    ]);
    let image_hash = result(&image)["hash"].as_str().unwrap().to_owned();
    let table_hash = result(&table)["hash"].as_str().unwrap().to_owned();
    let lacking = place.run(&["content", "has", &image_hash, never, &table_hash, never]);
    fs::remove_file(&fig).unwrap();
    let on_plan = put(
        "s1",
        "plan",
        "fig",
        "image",
        &image_hash,
        &["--alt", "a red patch"],
    );
    let on_roads = put("s2", "roads", "fig", "image", &image_hash, &[]);
    let again = put(
        "s1",
        "plan",
        "fig",
        "image",
        &image_hash,
        &["--alt", "a red patch"],
    );
    let table_item = put("s1", "plan", "times", "table", &table_hash, &[]);
    let missing = put("s1", "plan", "gone", "text", never, &[]);
    let wrong_kind = put("s1", "plan", "fig2", "image", &table_hash, &[]);
    // The same file put as an item's content is the same content, named by the same hash.
    let copy = place.dir.join("copy.png");
    fs::write(&copy, &figure).unwrap();
    let carried = place.run(&[
        "item",
        "put",
        "roads",
        "copy",
        "--kind",
        "image",
        "--file",
        copy.to_str().unwrap(),
        "--session",
        "s2",
    ]);
    let board = place.run(&["board", "get", "plan", "--session", "s1"]);
    let roads = place.run(&["board", "get", "roads", "--session", "s2"]);

    assert_eq!(result(&image)["size"], figure.len());
    assert_eq!(result(&lacking)["lacking"], json!([never]));
    let written = |output: &Output| {
        (
            result(output)["revision"].as_u64().unwrap(),
            result(output)["replaced"].as_bool().unwrap(),
        )
    };
    assert_eq!(written(&on_plan), (2, false));
    assert_eq!(written(&on_roads), (2, false));
    assert_eq!(
        written(&again),
        (2, true),
        "the same item again makes no revision"
    );
    assert_eq!(written(&table_item), (3, false));
    assert_eq!(code(&missing), Code::NoSuchContent);
    assert_eq!(code(&wrong_kind), Code::BadContent);
    let items = result(&board)["items"].as_array().unwrap().clone();
    assert_eq!(
        items[0]["content"],
        json!({"kind": "image", "hash": image_hash, "format": "png", "size": figure.len(), "width": 32, "height": 24, "alt": "a red patch"})
    );
    assert_eq!(
        items[1]["content"],
        json!({"kind": "table", "hash": table_hash, "size": result(&table)["size"], "columns": ["build", "seconds"], "rows": 1})
    );
    assert_eq!(items.len(), 2, "the refused puts left nothing");
    let roads = result(&roads)["items"].as_array().unwrap().clone();
    assert_eq!(roads[0]["content"]["hash"], image_hash.as_str());
    assert_eq!(roads[1]["content"]["hash"], image_hash.as_str());
    assert!(result(&carried)["revision"].as_u64().is_some());
    let mut kept: Vec<String> = fs::read_dir(place.store())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    kept.sort();
    let mut expected = vec![image_hash.clone(), table_hash.clone()];
    expected.sort();
    assert_eq!(kept, expected, "each content once");
}

/// A socket at `at` that passes each connection's call on to the canvas at `canvas`, and its answer back, and notes
/// the call's command and the bytes of its line: what a command line sent, call by call. Each call is a connection of
/// its own, as no command this test runs waits for events.
fn proxy(at: &Path, canvas: PathBuf) -> Arc<Mutex<Vec<(String, usize)>>> {
    let listener = UnixListener::bind(at).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&seen);
    thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { return };
            let mut call = String::new();
            BufReader::new(&client).read_line(&mut call).unwrap();
            let command: Value = serde_json::from_str(&call).unwrap();
            noted.lock().unwrap().push((
                command["request"]["command"].as_str().unwrap().to_owned(),
                call.len(),
            ));
            let canvas = UnixStream::connect(&canvas).unwrap();
            (&canvas).write_all(call.as_bytes()).unwrap();
            let mut answer = String::new();
            BufReader::new(&canvas).read_line(&mut answer).unwrap();
            (&client).write_all(answer.as_bytes()).unwrap();
        }
    });
    seen
}

#[test]
fn a_whole_board_goes_up_in_one_command_and_the_same_document_again_sends_no_file_and_changes_nothing()
 {
    let place = Place::new("apply");
    place.watch(pid(result(&place.run(&["start"]))));
    let through = place.dir.join("p.sock");
    let seen = proxy(&through, place.socket());
    // The command line, its calls passing through the proxy; and the calls it sent since it last ran.
    let run_through = |line: &[&str]| {
        let mut vars = place.vars();
        vars.retain(|(name, _)| *name != "CANVAS_SOCKET");
        vars.push(("CANVAS_SOCKET", through.clone().into_os_string()));
        let args: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let output = run(&args, &Env::new(vars, None));
        let calls: Vec<String> = std::mem::take(&mut *seen.lock().unwrap())
            .into_iter()
            .map(|(command, _)| command)
            .collect();
        (output, calls)
    };
    let sources = place.dir.join("sources");
    fs::create_dir_all(&sources).unwrap();
    let (before, after) = (png(32, 24), png(40, 30));
    fs::write(sources.join("note.txt"), "the plan, as written").unwrap();
    fs::write(sources.join("before.png"), &before).unwrap();
    fs::write(sources.join("after.png"), &after).unwrap();
    fs::write(
        sources.join("times.csv"),
        "build,seconds\n0.26.1,48\n0.26.2,41\n",
    )
    .unwrap();
    let file = |name: &str| sources.join(name).to_str().unwrap().to_owned();
    let mut document = json!({
        "title": "Before and after",
        "items": [
            {"id": "note", "content": {"kind": "text", "file": file("note.txt")}},
            {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "file": file("before.png"), "alt": "the old hair"}},
            {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "file": file("after.png")}},
            {"id": "times", "content": {"kind": "table", "file": file("times.csv")}}
        ],
        "layout": {"column": [{"item": "note"}, {"row": [{"item": "before"}, {"item": "after"}]}, {"item": "times"}]}
    });
    let layout = document["layout"].clone();
    let path = place.dir.join("compare.json");
    let apply = |document: &Value| {
        fs::write(&path, document.to_string()).unwrap();
        run_through(&[
            "board",
            "apply",
            "compare",
            "--file",
            path.to_str().unwrap(),
            "--session",
            "s1",
        ])
    };
    let applied = |output: &Output| {
        let result = result(output);
        (
            result["revision"].as_u64().unwrap(),
            result["created"].as_bool().unwrap(),
            result["changed"].as_bool().unwrap(),
        )
    };

    let (first, first_calls) = apply(&document);
    let (again, again_calls) = apply(&document);
    let board = place.run(&["board", "get", "compare", "--session", "s1"]);
    document["items"][2]["caption"] = json!("0.26.3");
    let (caption, caption_calls) = apply(&document);
    document["items"].as_array_mut().unwrap().pop();
    document["layout"]["column"].as_array_mut().unwrap().pop();
    let (fewer, _) = apply(&document);
    // Problems the command line finds, and one only the canvas can: neither sends the board, nor changes it.
    let mut broken = document.clone();
    broken["items"][0]["content"]["file"] = json!(file("gone.txt"));
    broken["layout"] = json!({"row": [{"item": "before"}, {"item": "legend"}]});
    let (refused_here, refused_here_calls) = apply(&broken);
    let mut unknown = document.clone();
    unknown["items"][1]["content"] =
        json!({"kind": "image", "hash": "0123456789abcdef0123456789abcdef"});
    let (refused_there, refused_there_calls) = apply(&unknown);
    let last = place.run(&["board", "get", "compare", "--session", "s1"]);

    assert_eq!(applied(&first), (1, true, true));
    assert_eq!(
        first_calls,
        [
            "content_has",
            "content_put",
            "content_put",
            "content_put",
            "content_put",
            "board_apply"
        ],
        "each file once, then the board in one call"
    );
    assert_eq!(
        (applied(&again), again_calls),
        (
            (1, false, false),
            vec!["content_has".to_owned(), "board_apply".to_owned()]
        ),
        "the same document again sends no file and makes no revision"
    );
    let shown = result(&board);
    assert_eq!(
        (&shown["title"], &shown["layout"]),
        (&json!("Before and after"), &layout)
    );
    let items = shown["items"].as_array().unwrap();
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| item["content"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "image", "image", "table"]);
    assert_eq!(
        (&items[1]["caption"], &items[1]["content"]["alt"]),
        (&json!("0.26.1"), &json!("the old hair"))
    );
    assert_eq!(
        (&items[2]["content"]["width"], &items[3]["content"]["rows"]),
        (&json!(40), &json!(2))
    );
    assert_eq!(
        (applied(&caption), caption_calls),
        (
            (2, false, true),
            vec!["content_has".to_owned(), "board_apply".to_owned()]
        ),
        "a changed caption sends no file"
    );
    assert_eq!(applied(&fewer), (3, false, true));
    let problems = |output: &Output| match output.answer() {
        Answer::Failed(failure) if failure.code == Code::BadDocument => failure
            .problems
            .iter()
            .map(|problem| (problem.at.clone(), problem.code))
            .collect::<Vec<_>>(),
        other => panic!("not a document's problems: {other:?}"),
    };
    assert_eq!(
        problems(&refused_here),
        [
            ("items[0]".to_owned(), Code::Io),
            ("layout".to_owned(), Code::BadLayout)
        ],
        "the command line finds every problem the document shows"
    );
    assert!(refused_here_calls.is_empty(), "{refused_here_calls:?}");
    assert_eq!(
        problems(&refused_there),
        [("items[1]".to_owned(), Code::NoSuchContent)]
    );
    assert_eq!(
        refused_there_calls,
        ["content_has", "board_apply"],
        "the canvas refused the board"
    );
    let last = result(&last);
    assert_eq!(last["revision"], 3, "neither refusal made a revision");
    assert_eq!(last["items"].as_array().unwrap().len(), 3);
    assert_eq!(last["items"][2]["caption"], "0.26.3");
}

#[test]
fn a_board_got_as_a_document_applies_back_as_it_is_whatever_wrote_it_and_an_edit_of_it_is_one_revision()
 {
    let place = Place::new("again");
    place.watch(pid(result(&place.run(&["start"]))));
    let sources = place.dir.join("sources");
    fs::create_dir_all(&sources).unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let path = sources.join(name);
        fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let talk = write(
        "talk.md",
        b"# The plan\n\nWhy we go.\n\n---\n\n## Steps\n\n- measure\n\n. . .\n\n- decide\n",
    );
    let notes = write("notes.md", b"# Notes\n\nkept as written");
    let plot = write("plot.png", &png(32, 24));
    let times = write("times.csv", b"build,seconds\n0.26.1,48\n0.26.2,41\n");
    let cube = write(
        "cube.glb",
        &cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0]}}),
            &[],
        ),
    );
    let main = write("main.rs", b"fn main() {\n    println!(\"hi\");\n}\n");
    let ogg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone-440hz-0.5s.ogg");
    let odds = write(
        "odds.json",
        json!({
            "title": "Odds and ends",
            "state": {"n": 0},
            "items": [
                {"id": "go", "content": {"kind": "styled", "spans": [{"text": "go", "link": "next"}]},
                 "links": {"next": [{"send": "next"}]}},
                {"id": "take", "content": {"kind": "sound", "file": ogg, "label": "The take", "volume": 0.5}}
            ],
            "when": [{"changes": "n", "do": [{"send": "turned", "values": ["n"]}]}]
        })
        .to_string()
        .as_bytes(),
    );
    let in_s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    // Boards of every kind the kit writes, and a document of what it writes none of.
    let made = [
        ("talk", in_s1(&["slides", "talk", "--file", &talk])),
        (
            "files",
            in_s1(&["show", &notes, &plot, &times, &cube, "--board", "files"]),
        ),
        (
            "view",
            in_s1(&["code", &main, "--mark", "2", "--board", "view"]),
        ),
        ("heard", in_s1(&["chat", "heard"])),
        (
            "song",
            in_s1(&["guitar", "chord", "song", "A7", "D7", "E7"]),
        ),
        (
            "blues",
            in_s1(&[
                "guitar",
                "progression",
                "blues",
                "I7 | IV7 | V7 | I7",
                "--key",
                "A",
                "--tempo",
                "90",
            ]),
        ),
        (
            "builds",
            in_s1(&[
                "chart", "builds", "--file", &times, "--x", "build", "--y", "seconds",
            ]),
        ),
        ("odds", in_s1(&["board", "apply", "odds", "--file", &odds])),
    ];
    let path = place.dir.join("document.json");
    let apply = |board: &str, document: &Value| {
        fs::write(&path, document.to_string()).unwrap();
        in_s1(&["board", "apply", board, "--file", path.to_str().unwrap()])
    };

    for (board, made) in &made {
        let board = *board;
        assert!(made.is_ok(), "{board}: {:?}", made.answer());
        let before = result(&in_s1(&["board", "get", board]))["revision"]
            .as_u64()
            .unwrap();
        let document = result(&in_s1(&["board", "get", board, "--document"])).clone();
        for gone in ["board", "session", "revision", "sound"] {
            assert!(document.get(gone).is_none(), "{board}: {document}");
        }
        let again = apply(board, &document);
        assert_eq!(
            (
                result(&again)["revision"].as_u64(),
                result(&again)["changed"].as_bool()
            ),
            (Some(before), Some(false)),
            "{board}: its document applied as it is makes no revision: {document}"
        );
    }
    let kinds: Vec<String> = made
        .iter()
        .flat_map(|&(board, _)| {
            let document = result(&in_s1(&["board", "get", board, "--document"])).clone();
            document["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["content"]["kind"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    for kind in [
        "markdown", "image", "table", "scene", "code", "styled", "sound", "feed", "draw", "button",
    ] {
        assert!(kinds.iter().any(|seen| seen == kind), "{kind}: {kinds:?}");
    }

    // An edit of such a document, written to a file one key a line to edit in place, is one revision, which keeps
    // every content as it was.
    let held = result(&in_s1(&["board", "get", "files"])).clone();
    let written = in_s1(&[
        "board",
        "get",
        "files",
        "--document",
        "--out",
        path.to_str().unwrap(),
    ]);
    assert_eq!(
        (
            &result(&written)["board"],
            &result(&written)["revision"],
            &result(&written)["path"]
        ),
        (&json!("files"), &held["revision"], &json!(path))
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.lines().count() > 20, "one key a line: {text}");
    let mut document: Value = serde_json::from_str(&text).unwrap();
    document["items"][1]["caption"] = json!("the plot, edited");
    let edited = apply("files", &document);
    let now = result(&in_s1(&["board", "get", "files"])).clone();
    assert_eq!(
        (
            result(&edited)["revision"].as_u64(),
            result(&edited)["changed"].as_bool()
        ),
        (Some(held["revision"].as_u64().unwrap() + 1), Some(true))
    );
    assert_eq!(now["items"][1]["caption"], "the plot, edited");
    for (index, item) in held["items"].as_array().unwrap().iter().enumerate() {
        assert_eq!(now["items"][index]["content"], item["content"], "{index}");
    }

    // What `board get` prints, applied as a document, changes nothing and says what to take instead.
    let refused = apply("files", &held);
    match refused.answer() {
        Answer::Failed(failure) => {
            assert_eq!(failure.code, Code::BadDocument);
            assert!(
                failure.problems[0].hint.contains("--document"),
                "{failure:?}"
            );
        }
        other => panic!("applied: {other:?}"),
    }
    assert_eq!(
        result(&in_s1(&["board", "get", "files"]))["revision"],
        now["revision"]
    );
}

#[test]
fn a_second_canvas_beside_one_that_answers_ends_at_once_and_says_why() {
    let place = Place::new("second");
    let first = place.run(&["start"]);
    place.watch(pid(result(&first)));

    let started = Instant::now();
    let mut second = Command::new(APP)
        .env_clear()
        .envs(place.vars())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    place.watch(second.id());
    let ended = loop {
        if let Some(status) = second.try_wait().unwrap() {
            break status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the second canvas did not end"
        );
        thread::sleep(Duration::from_millis(20));
    };

    assert!(!ended.success());
    let mut said = String::new();
    std::io::Read::read_to_string(&mut second.stderr.take().unwrap(), &mut said).unwrap();
    assert!(said.contains("already running"), "{said}");
    assert!(
        place.run(&["status"]).is_ok(),
        "the first canvas still answers"
    );
}

#[test]
fn boards_survive_a_restart_at_their_last_revision_their_images_with_them_and_an_older_revision_reads_back()
 {
    let place = Place::new("persist");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let figure = png(32, 24);
    let fig = place.dir.join("fig.png");
    fs::write(&fig, &figure).unwrap();
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let note = |text: &str| {
        place.run_with_input(
            &[
                "item",
                "put",
                "plan",
                "note",
                "--kind",
                "text",
                "--stdin",
                "--session",
                "s1",
            ],
            text.as_bytes(),
        )
    };
    result(&s1(&["board", "new", "plan", "--title", "The plan"]));
    result(&s1(&[
        "item",
        "put",
        "plan",
        "fig",
        "--kind",
        "image",
        "--file",
        fig.to_str().unwrap(),
    ]));
    assert_eq!(result(&note("first"))["revision"], 3);
    assert_eq!(result(&note("second"))["revision"], 4);
    let two_up = place.dir.join("layout.json");
    fs::write(
        &two_up,
        br#"{"row": [{"item": "fig"}, {"item": "note", "weight": 2}]}"#,
    )
    .unwrap();
    assert_eq!(
        result(&s1(&[
            "layout",
            "set",
            "plan",
            "--file",
            two_up.to_str().unwrap()
        ]))["revision"],
        5
    );
    let unknown = place.run_with_input(
        &["layout", "set", "plan", "--stdin", "--session", "s1"],
        br#"{"row": [{"item": "fig"}, {"item": "missing"}]}"#,
    );
    assert_eq!(
        code(&unknown),
        Code::BadLayout,
        "the canvas checks the items a layout names"
    );
    result(&place.run(&[
        "board",
        "new",
        "notes",
        "--title",
        "Notes",
        "--session",
        "s2",
    ]));
    fs::remove_file(&fig).unwrap();

    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);

    let listed: Vec<String> = result(&place.run(&["board", "list", "--all"]))["boards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|board| {
            format!(
                "{}/{} r{} {}",
                board["session"].as_str().unwrap(),
                board["board"].as_str().unwrap(),
                board["revision"],
                board["items"]
            )
        })
        .collect();
    assert_ne!(first, second);
    assert_eq!(
        listed,
        ["s1/plan r5 2", "s2/notes r1 0"],
        "every board, in the order it was made"
    );
    let latest = s1(&["board", "get", "plan"]);
    let older = s1(&["board", "get", "plan", "--revision", "3"]);
    let content = |board: &Output, item: usize| -> Vec<u8> {
        let hash = result(board)["items"][item]["content"]["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        fs::read(place.store().join(hash)).unwrap()
    };
    assert_eq!(
        content(&latest, 0),
        figure,
        "the image outlived its source and the restart"
    );
    assert_eq!(content(&latest, 1), b"second");
    assert_eq!(
        result(&latest)["layout"],
        serde_json::json!({"row": [{"item": "fig"}, {"item": "note", "weight": 2.0}]}),
        "the layout came back with its revision"
    );
    assert_eq!(result(&older)["revision"], 3);
    assert_eq!(result(&older)["layout"], Value::Null, "revision 3 had none");
    assert_eq!(content(&older, 1), b"first");
    assert_eq!(
        code(&s1(&["board", "get", "plan", "--revision", "6"])),
        Code::NoSuchRevision
    );
    // The numbers go on from where they were.
    assert_eq!(result(&note("third"))["revision"], 6);
    let status = place.run(&["status"]);
    let status = result(&status);
    assert_eq!(
        (status["sessions"].as_u64(), status["boards"].as_u64()),
        (Some(2), Some(2))
    );
}

#[test]
fn a_value_set_from_the_command_line_reads_back_after_a_restart_and_the_same_document_leaves_it_alone()
 {
    let place = Place::new("state");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let starting = json!({"bpm": 90, "key": "Am", "looped": false});
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({"title": "Song", "state": starting}).to_string(),
    )
    .unwrap();
    let apply = |more: &[&str]| {
        let mut line = vec![
            "board",
            "apply",
            "song",
            "--file",
            document.to_str().unwrap(),
        ];
        line.extend(more);
        let output = s1(&line);
        let result = result(&output);
        (
            result["revision"].as_u64().unwrap(),
            result["changed"].as_bool().unwrap(),
        )
    };
    let values = place.dir.join("values.json");
    fs::write(&values, br#"{"looped": true}"#).unwrap();
    let state = |line: &[&str]| result(&s1(line))["state"].clone();
    let changed = |output: Output| result(&output)["changed"].as_bool().unwrap();

    assert_eq!(apply(&[]), (1, true));
    assert_eq!(state(&["state", "get", "song"]), starting);
    assert!(changed(s1(&[
        "state",
        "set",
        "song",
        "bpm=120",
        "key=A minor"
    ])));
    assert!(changed(s1(&[
        "state",
        "set",
        "song",
        "--file",
        values.to_str().unwrap()
    ])));
    assert!(
        !changed(place.run_with_input(
            &["state", "set", "song", "--stdin", "--session", "s1"],
            br#"{"bpm": 120}"#,
        )),
        "a value set to what it is changes nothing"
    );
    assert_eq!(
        code(&s1(&["state", "set", "song", "bpm=fast"])),
        Code::BadArguments,
        "a word that does not read as its name's type is refused before it is sent"
    );
    assert_eq!(
        code(&s1(&["state", "set", "song", "tempo=1"])),
        Code::NoSuchState
    );
    assert_eq!(
        result(&s1(&["board", "list"]))["boards"][0]["revision"],
        1,
        "values are no revision"
    );

    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);

    let set = json!({"bpm": 120, "key": "A minor", "looped": true});
    assert_ne!(first, second);
    assert_eq!(
        state(&["state", "get", "song"]),
        set,
        "the values came back with the restart"
    );
    assert_eq!(
        state(&["state", "get", "song", "key"]),
        json!({"key": "A minor"})
    );
    assert_eq!(apply(&[]), (1, false));
    assert_eq!(
        state(&["state", "get", "song"]),
        set,
        "the same document leaves the values alone"
    );
    assert_eq!(
        result(&s1(&["board", "get", "song"]))["state"],
        starting,
        "the board gives the starting values its document declares"
    );
    assert_eq!(
        apply(&["--reset-state"]),
        (1, false),
        "starting again is no revision"
    );
    assert_eq!(state(&["state", "get", "song"]), starting);
}

#[test]
fn each_control_the_stand_in_operates_changes_its_value_which_the_agent_reads_and_a_restart_keeps()
{
    let place = Place::new("controls");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [
                {"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}},
                {"id": "loop", "content": {"kind": "toggle", "label": "Loop", "value": "looped"}},
                {"id": "chord", "content": {"kind": "choice", "label": "Chord", "value": "chord", "options": ["C", "G", "Am"]}},
                {"id": "level", "content": {"kind": "slider", "label": "Level", "value": "level", "min": 0, "max": 100, "step": 25}},
                {"id": "tempo", "content": {"kind": "number", "label": "Tempo", "value": "bpm", "min": 40, "max": 400, "step": 2}},
                {"id": "notes", "content": {"kind": "field", "label": "Notes", "value": "notes", "lines": 3}}
            ],
            "state": {"plays": 0, "looped": false, "chord": "C", "level": 0, "bpm": 90, "notes": ""}
        })
        .to_string(),
    )
    .unwrap();
    let state =
        || result(&place.run(&["state", "get", "song", "--session", "s1"]))["state"].clone();
    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);

    // The last option of three side by side, a quarter along the slider, half the number's width to the right, and
    // two lines typed into the field.
    let values = stand_in(
        &place,
        "song",
        json!([
            {"click": "play"},
            {"click": "play"},
            {"click": "loop"},
            {"click": "chord", "at": [0.95, 0.5]},
            {"click": "level", "at": [0.25, 0.5]},
            {"drag": "tempo", "from": [0.5, 0.5], "to": [1.0, 0.5]},
            {"click": "notes"},
            {"type": "first line"},
            {"key": "Enter"},
            {"type": "second"}
        ]),
    );
    let read = state();
    let revision =
        result(&place.run(&["board", "list", "--session", "s1"]))["boards"][0]["revision"].clone();
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    let back = state();

    let bpm = &values["bpm"];
    assert!(
        bpm.as_u64()
            .is_some_and(|bpm| bpm > 90 && bpm <= 400 && bpm % 2 == 0),
        "dragged to {bpm}"
    );
    let mut operated = json!({"plays": 2, "looped": true, "chord": "Am", "level": 25, "notes": "first line\nsecond"});
    operated["bpm"] = bpm.clone();
    assert_eq!(values, operated);
    assert_eq!(read, values, "the agent reads what the controls set");
    assert_eq!(revision, 1, "a control's change is no revision");
    assert_ne!(first, second);
    assert_eq!(back, values, "the values came back with the restart");
}

#[test]
fn a_watcher_waiting_for_events_wakes_on_a_press_the_stand_in_makes_and_the_press_outlives_a_restart()
 {
    let place = Place::new("events");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [
                {"id": "loop", "content": {"kind": "toggle", "label": "Loop", "value": "looped"}},
                {"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}
            ],
            "state": {"looped": false, "plays": 0}
        })
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    // The watcher: `canvas events --since 0 --wait 20` on a thread of its own, through the command line's library.
    let vars = place.vars();
    let watcher = thread::spawn(move || {
        let line: Vec<String> = ["events", "--since", "0", "--wait", "20", "--session", "s1"]
            .map(String::from)
            .to_vec();
        let output = run(&line, &Env::new(vars, None));
        (output, Instant::now())
    });
    // Waiting by now; were it not, the press would answer it at once all the same.
    thread::sleep(Duration::from_millis(500));
    let clicked = Instant::now();
    // The toggle's change is state, and wakes no watcher; the press does.
    let values = stand_in(
        &place,
        "song",
        json!([{"click": "loop"}, {"click": "play"}]),
    );
    let (woken, at) = watcher.join().unwrap();
    let page = result(&woken).clone();
    let next = page["next"].as_u64().unwrap().to_string();
    let after = place.run(&["events", "--since", &next, "--wait", "0", "--session", "s1"]);
    let other = place.run(&["events", "--session", "s2"]);
    let events = place.state().join("events");

    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    let back = place.run(&["events", "--since", "0", "--session", "s1"]);

    assert_eq!(values, json!({"looped": true, "plays": 1}));
    assert!(
        at >= clicked && at - clicked < Duration::from_secs(10),
        "woken {:?} after the click",
        at.saturating_duration_since(clicked)
    );
    let pressed = &page["events"];
    assert_eq!(pressed.as_array().unwrap().len(), 1, "{page}");
    let event = &pressed[0];
    assert_eq!(event["seq"], 1);
    assert_eq!(event["session"], "s1");
    assert_eq!(event["board"], "song");
    assert_eq!(event["by"], "stand_in");
    assert_eq!(event["kind"], "press");
    assert_eq!(event["payload"], json!({"item": "play", "label": "Play"}));
    let time = event["time"].as_f64().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    assert!((now - time).abs() < 60.0, "{time} against {now}");
    assert_eq!(
        (page["next"].clone(), page["dropped"].clone()),
        (json!(1), json!(0))
    );
    assert_eq!(
        result(&after),
        &json!({"events": [], "next": 1, "dropped": 0}),
        "nothing after `next`, at once"
    );
    assert_eq!(
        result(&other),
        &json!({"events": [], "next": 0, "dropped": 0}),
        "another session sees none of s1's events"
    );
    assert_eq!(mode(&events), 0o700);
    assert_eq!(mode(&events.join("s1.jsonl")), 0o600);
    assert_ne!(first, second);
    assert_eq!(
        result(&back)["events"],
        *pressed,
        "the press came back with the restart"
    );
    assert_eq!(result(&back)["next"], 1);
}

/// What a command that prints line after line writes, handed on a line at a time with when it came, as a monitor
/// reading `canvas watch` sees it.
struct Lines {
    open: Vec<u8>,
    each: mpsc::Sender<(String, Instant)>,
}

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let at = Instant::now();
        self.open.extend_from_slice(bytes);
        while let Some(end) = self.open.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.open.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line[..end]).into_owned();
            // INTENTIONAL: a test that stopped listening has failed already.
            let _ = self.each.send((line, at));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_watcher_gets_the_press_the_stand_in_makes_as_its_next_line_and_hears_when_the_canvas_ends() {
    let place = Place::new("watch");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [{"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}],
            "state": {"plays": 0}
        })
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let before = place.run(&["status"]);

    // The watcher: `canvas watch` on a thread of its own, through the command line's library, each line it prints
    // handed on with when it came; and one of another session.
    let watcher = |session: &'static str| {
        let vars = place.vars();
        let (each, lines) = mpsc::channel();
        let running = thread::spawn(move || {
            let line: Vec<String> = ["watch", "--session", session].map(String::from).to_vec();
            let mut out = Lines {
                open: Vec::new(),
                each,
            };
            run_to(&line, &Env::new(vars, None), &mut out)
        });
        (running, lines)
    };
    let (watching, lines) = watcher("s1");
    let (other, other_lines) = watcher("s2");
    let within = Duration::from_secs(10);
    let (answer, _) = lines.recv_timeout(within).expect("the answer line");
    let (other_answer, _) = other_lines.recv_timeout(within).expect("the answer line");
    let counted = place.run(&["status"]);

    let sent = Instant::now();
    let values = stand_in(&place, "song", json!([{"click": "play"}]));
    let (pressed, at) = lines
        .recv_timeout(within)
        .expect("the press, as the next line");
    let lag = at.saturating_duration_since(sent);
    eprintln!(
        "lag: {:.2} ms from the stand-in's call to the watcher's line",
        lag.as_secs_f64() * 1000.0
    );
    let other_heard = other_lines.try_recv();

    assert!(place.run(&["stop"]).is_ok());
    let ended = watching.join().unwrap();
    let other_ended = other.join().unwrap();

    assert_eq!(result(&before)["watchers"], 0);
    assert_eq!(
        serde_json::from_str::<Value>(&answer).unwrap(),
        json!({"ok": true, "result": {"since": 0, "dropped": 0}})
    );
    assert_eq!(answer, other_answer);
    assert_eq!(
        result(&counted)["watchers"],
        2,
        "status counts the watchers"
    );
    assert_eq!(values, json!({"plays": 1}));
    let event: Value = serde_json::from_str(&pressed).unwrap();
    assert_eq!(event["seq"], 1);
    assert_eq!(
        (event["session"].as_str(), event["board"].as_str()),
        (Some("s1"), Some("song"))
    );
    assert_eq!(event["by"], "stand_in");
    assert_eq!(event["kind"], "press");
    assert_eq!(event["payload"], json!({"item": "play", "label": "Play"}));
    assert!(lag < within, "{lag:?}");
    assert!(
        other_heard.is_err(),
        "another session's watcher hears none of s1's events"
    );
    for (output, lines) in [(&ended, &lines), (&other_ended, &other_lines)] {
        assert_eq!(code(output), Code::NotRunning, "the canvas ended the watch");
        assert!(!output.is_ok());
        assert!(lines.try_recv().is_err(), "no line more");
    }
}

/// The variable that makes this test binary the `canvas` command line (canvas #47): set to the words of a command
/// line as a JSON array, the binary run again with the arguments of [`canvas_child`] runs them as the `canvas` binary
/// does ([`the_command_line_as_a_child_of_a_lag_test`]). The lag tests spawn command lines as an agent does, and the
/// `canvas` binary itself is not built for this package's tests, so its library, built here, stands in for it.
const AS_CANVAS: &str = "SCL_AS_CANVAS";

/// How many runs a lag figure is the median of (owner, 2026-12-12).
const LAG_RUNS: usize = 20;

/// The owner's bound for the median lag from an input to its event's line on a watcher (2026-12-12).
const PRESS_TO_LINE_BOUND: Duration = Duration::from_millis(50);

/// The owner's bound for the median lag from the command line starting an apply to the frame that shows it
/// (2026-12-12).
const APPLY_TO_FRAME_BOUND: Duration = Duration::from_millis(100);

/// Not a test: the `canvas` command line, run as a child process of a lag test ([`canvas_child`]), which reads what
/// it prints. It prints as the `canvas` binary does, each line straight to stdout past the test harness's capture, and
/// exits with the binary's code. Run as a test, without [`AS_CANVAS`] set, it does nothing.
#[test]
#[ignore = "the command line a lag test runs as a child process, not a test of its own"]
fn the_command_line_as_a_child_of_a_lag_test() {
    let Some(words) = std::env::var_os(AS_CANVAS) else {
        return;
    };
    let words: Vec<String> = serde_json::from_str(words.to_str().unwrap()).unwrap();
    let mut stdout = std::io::stdout().lock();
    let output = run_to(&words, &Env::of_process(), &mut stdout);
    writeln!(stdout, "{}", output.line().unwrap()).unwrap();
    stdout.flush().unwrap();
    std::process::exit(if output.is_ok() { 0 } else { 1 });
}

/// The command line `line` as a child process of this place, as an agent runs `canvas`: this test binary run again as
/// the command line ([`AS_CANVAS`]), its stdout piped. The test harness writes a line of its own to stdout before the
/// command line's, which [`answer_lines`] passes over.
fn canvas_child(place: &Place, line: &[&str]) -> Command {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--ignored",
            "--exact",
            "the_command_line_as_a_child_of_a_lag_test",
            "--test-threads=1",
            "-q",
        ])
        .env(AS_CANVAS, serde_json::to_string(line).unwrap())
        .envs(place.vars())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    child
}

/// The lines of a command line's stdout that are JSON objects, each as it is read, with when: the command line's
/// own, passing over what the test harness of [`canvas_child`] writes around them.
fn answer_lines(stdout: impl std::io::Read + Send + 'static) -> mpsc::Receiver<(String, Instant)> {
    let (each, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            let at = Instant::now();
            if line.starts_with('{') && each.send((line, at)).is_err() {
                return;
            }
        }
    });
    lines
}

/// The median of `figures`: the middle one, or the mean of the two middle ones of an even count.
fn median(figures: &[Duration]) -> Duration {
    let mut sorted = figures.to_vec();
    sorted.sort();
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2
    } else {
        sorted[middle]
    }
}

/// `duration` in milliseconds, to two places.
fn ms(duration: Duration) -> String {
    format!("{:.2}", duration.as_secs_f64() * 1000.0)
}

/// The date and time now, in UTC, as `2026-12-12 14:03:07 UTC`.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (days, of_day) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date, after Howard Hinnant's `civil_from_days`.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let of_era = shifted % 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60
    )
}

/// The figures of a lag test (canvas #47): their least, median and most on stderr, which `--nocapture` shows; with
/// `CANVAS_LAG_OUT` set, every figure and then those three appended to the file it names, as a block headed by the
/// test's name and the date, and never without it. On this machine the median is then held under `bound`; with `CI`
/// set it is held to no bound, as the bounds are this machine's and a shared runner's software renderer is neither.
fn hold_lag(test: &str, what: &str, figures: &[Duration], bound: Duration) {
    let (least, middle, most) = (
        *figures.iter().min().unwrap(),
        median(figures),
        *figures.iter().max().unwrap(),
    );
    let summary = format!(
        "min {} ms, median {} ms, max {} ms over {} runs",
        ms(least),
        ms(middle),
        ms(most),
        figures.len()
    );
    eprintln!("lag, {what}: {summary}");
    if let Some(out) = std::env::var_os("CANVAS_LAG_OUT") {
        let runs: Vec<String> = figures.iter().map(|figure| ms(*figure)).collect();
        let block = format!(
            "{test}, {}\n{what}, in ms, run by run: {}\n{summary}\n\n",
            utc_now(),
            runs.join(" ")
        );
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&out)
            .unwrap_or_else(|error| {
                panic!("CANVAS_LAG_OUT {}: {error}", Path::new(&out).display())
            });
        file.write_all(block.as_bytes()).unwrap();
    }
    if std::env::var_os("CI").is_some() {
        eprintln!("lag, {what}: on CI, held to no bound");
        return;
    }
    assert!(
        middle < bound,
        "lag, {what}: the median, {} ms, passes the owner's bound of {} ms ({summary})",
        ms(middle),
        ms(bound)
    );
}

#[test]
fn lag_from_a_stand_in_press_to_its_line_on_a_watchers_stdout_is_held_under_50_ms_at_the_median_of_20()
 {
    let place = Place::new("lag-press");
    place.watch(pid(result(&place.run(&["start"]))));
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [{"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}],
            "state": {"plays": 0}
        })
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    // The watcher: `canvas watch` as a child process, whose stdout is read line by line as it comes.
    let mut watcher = canvas_child(&place, &["watch", "--session", "s1"])
        .spawn()
        .unwrap();
    let lines = answer_lines(watcher.stdout.take().unwrap());
    let within = Duration::from_secs(10);
    let (answer, _) = lines.recv_timeout(within).expect("the watch's answer line");
    assert_eq!(
        serde_json::from_str::<Value>(&answer).unwrap(),
        json!({"ok": true, "result": {"since": 0, "dropped": 0}})
    );

    // One press at a time, each sent once the line of the one before was read, and timed from just before its
    // request is sent to the moment its line is read.
    let mut figures = Vec::new();
    for press in 1..=LAG_RUNS {
        let sent = Instant::now();
        let values = stand_in(&place, "song", json!([{"click": "play"}]));
        let (line, at) = lines
            .recv_timeout(within)
            .unwrap_or_else(|_| panic!("press {press}: no line on the watcher"));
        figures.push(at.saturating_duration_since(sent));
        assert_eq!(values, json!({"plays": press}), "press {press}");
        let event: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(event["seq"], press, "press {press}: its own event: {event}");
        assert_eq!(
            (event["session"].as_str(), event["board"].as_str()),
            (Some("s1"), Some("song")),
            "{event}"
        );
        assert_eq!(event["by"], "stand_in", "{event}");
        assert_eq!(event["kind"], "press", "{event}");
        assert_eq!(
            event["payload"],
            json!({"item": "play", "label": "Play"}),
            "{event}"
        );
    }

    assert!(place.run(&["stop"]).is_ok());
    let deadline = Instant::now() + within;
    while watcher.try_wait().unwrap().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if watcher.try_wait().unwrap().is_none() {
        // INTENTIONAL: best effort; the assertion below says what went wrong.
        let _ = watcher.kill();
        let _ = watcher.wait();
        panic!("the watcher did not end with the canvas");
    }
    let (last, _) = lines.recv_timeout(within).expect("the watch's last line");
    assert_eq!(
        serde_json::from_str::<Value>(&last).unwrap()["error"]["code"],
        "not_running",
        "the canvas ended the watch: {last}"
    );
    hold_lag(
        "lag_from_a_stand_in_press_to_its_line_on_a_watchers_stdout",
        "from a stand-in press to its line on a watcher's stdout",
        &figures,
        PRESS_TO_LINE_BOUND,
    );
}

#[test]
fn lag_from_the_command_line_starting_an_apply_to_the_frame_that_shows_it_is_held_under_100_ms_at_the_median_of_20()
 {
    let place = Place::rendering("lag-apply");
    // Small pictures: the figure is of the path, not of a large picture's pixels.
    let started = run(
        &["start".to_owned()],
        &Env::new(
            place
                .vars()
                .into_iter()
                .chain([("CANVAS_RENDER_SIZE", OsString::from("320x200"))]),
            None,
        ),
    );
    place.watch(pid(result(&started)));
    let path = |name: &str| place.dir.join(name).to_str().unwrap().to_owned();

    let mut figures = Vec::new();
    let mut before: Option<image::RgbImage> = None;
    for apply in 1..=LAG_RUNS {
        // Each apply a new revision: the title and the text change.
        let document = path(&format!("lag-{apply}.json"));
        fs::write(
            &document,
            json!({
                "title": format!("Lag {apply}"),
                "items": [{"id": "count", "content": {"kind": "text", "text": format!("Applied {apply} times")}}]
            })
            .to_string(),
        )
        .unwrap();
        let picture = path(&format!("lag-{apply}.png"));
        let mut command = canvas_child(
            &place,
            &[
                "board",
                "apply",
                "lag",
                "--file",
                &document,
                "--snapshot",
                &picture,
                "--session",
                "s1",
            ],
        );
        let spawned = std::time::SystemTime::now();
        let child = command.output().unwrap();
        let printed = String::from_utf8_lossy(&child.stdout);
        let line = printed
            .lines()
            .rfind(|line| line.starts_with('{'))
            .unwrap_or_else(|| {
                panic!("apply {apply}: the command line printed no answer: {printed}")
            });
        let answer: Value = serde_json::from_str(line).unwrap();
        assert!(child.status.success(), "apply {apply}: {answer}");
        let made = &answer["result"];
        assert_eq!(
            made["revision"], apply,
            "apply {apply}: a new revision: {made}"
        );
        let saved = &made["snapshot"]["result"];
        assert_eq!(
            saved["revision"], made["revision"],
            "apply {apply}: the picture shows the applied revision: {made}"
        );
        assert_eq!(
            (&saved["width"], &saved["height"]),
            (&json!(320), &json!(200)),
            "{made}"
        );
        let drawn_at = saved["drawn_at"]
            .as_u64()
            .unwrap_or_else(|| panic!("apply {apply}: no drawn_at: {made}"));
        let spawned_at = spawned
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros();
        let lag = u128::from(drawn_at)
            .checked_sub(spawned_at)
            .unwrap_or_else(|| {
                panic!("apply {apply}: drawn at {drawn_at} us, before the spawn at {spawned_at} us")
            });
        figures.push(Duration::from_micros(u64::try_from(lag).unwrap()));
        // And the picture differs from the one before, as its title and its text do.
        let shown = image::open(&picture).unwrap().into_rgb8();
        if let Some(before) = &before {
            assert_ne!(
                before, &shown,
                "apply {apply}: the picture changed with the board"
            );
        }
        before = Some(shown);
    }
    hold_lag(
        "lag_from_the_command_line_starting_an_apply_to_the_frame_that_shows_it",
        "from the command line starting an apply to the frame that shows it",
        &figures,
        APPLY_TO_FRAME_BOUND,
    );
}

#[test]
fn a_changed_caption_travels_as_one_short_patch_and_a_patch_with_problems_changes_nothing() {
    let place = Place::new("patch");
    place.watch(pid(result(&place.run(&["start"]))));
    let through = place.dir.join("p.sock");
    let seen = proxy(&through, place.socket());
    // The command line, its calls passing through the proxy; and the calls it sent since it last ran, each with the
    // bytes of its line.
    let run_through = |line: &[&str]| {
        let mut vars = place.vars();
        vars.retain(|(name, _)| *name != "CANVAS_SOCKET");
        vars.push(("CANVAS_SOCKET", through.clone().into_os_string()));
        let args: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let output = run(&args, &Env::new(vars, None));
        (output, std::mem::take(&mut *seen.lock().unwrap()))
    };
    let sources = place.dir.join("sources");
    fs::create_dir_all(&sources).unwrap();
    fs::write(sources.join("before.png"), png(32, 24)).unwrap();
    fs::write(sources.join("after.png"), png(40, 30)).unwrap();
    fs::write(sources.join("next.png"), png(48, 36)).unwrap();
    let file = |name: &str| sources.join(name).to_str().unwrap().to_owned();
    let document = place.dir.join("compare.json");
    fs::write(
        &document,
        json!({
            "title": "Before and after",
            "items": [
                {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "file": file("before.png")}},
                {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "file": file("after.png")}}
            ],
            "layout": {"row": [{"item": "before"}, {"item": "after"}]}
        })
        .to_string(),
    )
    .unwrap();
    let (applied, _) = run_through(&[
        "board",
        "apply",
        "compare",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let path = place.dir.join("patch.json");
    let patch_on = |board: &str, changes: &Value| {
        fs::write(&path, changes.to_string()).unwrap();
        run_through(&[
            "board",
            "patch",
            board,
            "--file",
            path.to_str().unwrap(),
            "--session",
            "s1",
        ])
    };
    let patch = |changes: &Value| patch_on("compare", changes);
    let patched = |output: &Output| {
        let result = result(output);
        (
            result["revision"].as_u64().unwrap(),
            result["changed"].as_bool().unwrap(),
        )
    };
    let commands = |calls: &[(String, usize)]| -> Vec<String> {
        calls.iter().map(|(command, _)| command.clone()).collect()
    };
    let caption_change = json!([{"set": {"item": "after", "caption": "0.26.3"}}]);

    let (caption, caption_calls) = patch(&caption_change);
    let (same, same_calls) = patch(&caption_change);
    let (grown, grown_calls) = patch(&json!([
        {"put": {"id": "next", "caption": "0.26.4", "content": {"kind": "image", "file": file("next.png"), "alt": "the new hair"}}},
        {"layout": {"row": [{"item": "before"}, {"item": "after"}, {"item": "next"}]}},
        {"remove": "before"},
        {"title": "Three builds"}
    ]));
    // Problems only the canvas can find, as it needs the board for them: an item it lacks, and a layout that names it.
    let (refused, refused_calls) = patch(&json!([
        {"set": {"item": "legend", "caption": "Read left to right"}},
        {"layout": {"row": [{"item": "after"}, {"item": "legend"}]}}
    ]));
    let (elsewhere, _) = patch_on("nope", &caption_change);
    let board = place.run(&["board", "get", "compare", "--session", "s1"]);

    assert!(applied.is_ok(), "{:?}", applied.answer());
    assert_eq!(patched(&caption), (2, true));
    assert_eq!(commands(&caption_calls), ["board_patch"], "one call");
    let (_, bytes) = caption_calls[0];
    assert!(
        bytes < 200,
        "a changed caption is a call of {bytes} bytes, the whole board's being far more"
    );
    assert_eq!(
        (patched(&same), commands(&same_calls)),
        ((2, false), vec!["board_patch".to_owned()]),
        "the same caption again makes no revision"
    );
    assert_eq!(patched(&grown), (3, true), "four changes, one revision");
    assert_eq!(
        commands(&grown_calls),
        ["content_has", "content_put", "board_patch"],
        "the new figure travels once, before the patch"
    );
    let Answer::Failed(failure) = refused.answer() else {
        panic!("{:?}", refused.answer())
    };
    let found: Vec<(&str, Code)> = failure
        .problems
        .iter()
        .map(|problem| (problem.at.as_str(), problem.code))
        .collect();
    assert_eq!(
        found,
        [
            ("changes[0]", Code::NoSuchItem),
            ("changes[1]", Code::BadLayout)
        ]
    );
    assert_eq!(
        commands(&refused_calls),
        ["board_patch"],
        "the canvas refused it"
    );
    let Answer::Failed(missing) = elsewhere.answer() else {
        panic!("{:?}", elsewhere.answer())
    };
    assert_eq!(missing.code, Code::NoSuchBoard);
    let board = result(&board);
    assert_eq!(
        (&board["title"], &board["revision"]),
        (&json!("Three builds"), &json!(3)),
        "the refusals changed nothing"
    );
    assert_eq!(
        board["layout"],
        json!({"row": [{"item": "after"}, {"item": "next"}]}),
        "the removed item left the layout"
    );
    let items = board["items"].as_array().unwrap();
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["after", "next"]);
    assert_eq!(
        (
            &items[0]["caption"],
            &items[1]["caption"],
            &items[1]["content"]["alt"],
            &items[1]["content"]["width"]
        ),
        (
            &json!("0.26.3"),
            &json!("0.26.4"),
            &json!("the new hair"),
            &json!(48)
        )
    );
}

#[test]
fn files_go_up_in_one_short_command_each_the_kind_its_name_says_and_the_same_files_again_send_none()
{
    let place = Place::new("show");
    place.watch(pid(result(&place.run(&["start"]))));
    let through = place.dir.join("p.sock");
    let seen = proxy(&through, place.socket());
    // The command line, its calls passing through the proxy; and the calls it sent since it last ran.
    let run_through = |line: &[&str]| {
        let mut vars = place.vars();
        vars.retain(|(name, _)| *name != "CANVAS_SOCKET");
        vars.push(("CANVAS_SOCKET", through.clone().into_os_string()));
        let args: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let output = run(&args, &Env::new(vars, None));
        let calls: Vec<String> = std::mem::take(&mut *seen.lock().unwrap())
            .into_iter()
            .map(|(command, _)| command)
            .collect();
        (output, calls)
    };
    let sources = place.dir.join("sources");
    fs::create_dir_all(&sources).unwrap();
    fs::write(sources.join("notes.md"), "# Where we are").unwrap();
    fs::write(sources.join("plot.png"), png(40, 30)).unwrap();
    fs::write(
        sources.join("times.csv"),
        "build,seconds\n0.26.1,48\n0.26.2,41\n",
    )
    .unwrap();
    // A picture saved without an extension, and a file that starts as a PNG and is none.
    fs::write(sources.join("shot"), png(16, 12)).unwrap();
    fs::write(
        sources.join("broken.png"),
        b"\x89PNG\r\n\x1a\nnot a picture",
    )
    .unwrap();
    let file = |name: &str| sources.join(name).to_str().unwrap().to_owned();
    let (notes, plot) = (file("notes.md"), file("plot.png"));
    let show = ["show", notes.as_str(), plot.as_str(), "--session", "s1"];

    let (first, first_calls) = run_through(&show);
    let (again, again_calls) = run_through(&show);
    let board = place.run(&["board", "get", "show", "--session", "s1"]);
    let (other, _) = run_through(&[
        "show",
        &file("times.csv"),
        &file("shot"),
        "--board",
        "review",
        "--title",
        "The review",
        "--session",
        "s1",
    ]);
    let review = place.run(&["board", "get", "review", "--session", "s1"]);
    // Only the canvas can tell that a picture does not decode: it refuses the board, which stays as it was.
    let (refused, refused_calls) = run_through(&[
        "show",
        notes.as_str(),
        &file("broken.png"),
        "--session",
        "s1",
    ]);
    let last = place.run(&["board", "get", "show", "--session", "s1"]);

    let files = json!([
        {"file": notes, "item": "notes", "kind": "markdown"},
        {"file": plot, "item": "plot", "kind": "image"}
    ]);
    assert_eq!(
        result(&first),
        &json!({"board": "show", "revision": 1, "created": true, "changed": true, "files": files})
    );
    assert_eq!(
        first_calls,
        ["content_has", "content_put", "content_put", "board_apply"],
        "each file once, then the board in one call"
    );
    assert_eq!(
        result(&again),
        &json!({"board": "show", "revision": 1, "created": false, "changed": false, "files": files})
    );
    assert_eq!(
        again_calls,
        ["content_has", "board_apply"],
        "the same files again send none and make no revision"
    );
    let shown = result(&board);
    assert_eq!(
        shown["title"], "show",
        "a board without a title takes its id"
    );
    let items = |board: &Value| -> Vec<(String, String, String)> {
        board["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["id"].as_str().unwrap().to_owned(),
                    item["title"].as_str().unwrap().to_owned(),
                    item["content"]["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let owned = |items: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
        items
            .iter()
            .map(|(id, title, kind)| ((*id).to_owned(), (*title).to_owned(), (*kind).to_owned()))
            .collect()
    };
    assert_eq!(
        items(shown),
        owned(&[
            ("notes", "notes.md", "markdown"),
            ("plot", "plot.png", "image")
        ])
    );
    assert_eq!(
        (
            &shown["items"][1]["content"]["width"],
            &shown["items"][1]["content"]["height"]
        ),
        (&json!(40), &json!(30))
    );
    assert_eq!(result(&other)["created"], true);
    let review = result(&review);
    assert_eq!(review["title"], "The review");
    assert_eq!(
        items(review),
        owned(&[("times", "times.csv", "table"), ("shot", "shot", "image")])
    );
    assert_eq!(review["items"][1]["content"]["width"], 16);
    let Answer::Failed(failure) = refused.answer() else {
        panic!("{:?}", refused.answer())
    };
    let problems: Vec<(&str, Option<&str>, Code)> = failure
        .problems
        .iter()
        .map(|problem| {
            (
                problem.at.as_str(),
                problem.item.as_ref().map(|item| item.as_str()),
                problem.code,
            )
        })
        .collect();
    assert_eq!(
        (failure.code, problems),
        (
            Code::BadDocument,
            vec![("items[1]", Some("broken"), Code::BadContent)]
        )
    );
    assert_eq!(
        refused_calls,
        ["content_has", "content_put", "board_apply"],
        "the canvas refused the board"
    );
    let last = result(&last);
    assert_eq!(
        (&last["revision"], items(last).len()),
        (&json!(1), 2),
        "the refusal changed nothing"
    );
}

/// The most a channel of a picture may differ from what it shows and still count as the same: two steps of sRGB, over
/// the float wobble two renderers disagree by, as symbios-avatar's goldens allow.
const STEPS: u8 = 2;

/// The share of a picture's pixels that may be past [`STEPS`] from its golden, as symbios-avatar's goldens allow.
const GOLDEN_SHARE: f64 = 0.005;

/// An image of `width` by `height` pixels of noise from `seed`, each pixel unlike its neighbours, so that a picture
/// holds it in one place only: a small integer hash, the same on every machine.
fn noise(width: u32, height: u32, seed: u32) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        let mut hash = x.wrapping_mul(0x9E37_79B9)
            ^ y.wrapping_mul(0x85EB_CA6B)
            ^ seed.wrapping_mul(0xC2B2_AE35);
        hash ^= hash >> 15;
        hash = hash.wrapping_mul(0x2C1B_3C6D);
        hash ^= hash >> 12;
        let [red, green, blue, _] = hash.to_le_bytes();
        image::Rgb([red, green, blue])
    })
}

/// `image` as a PNG file.
fn png_of(image: &image::RgbImage) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut file = Vec::new();
    image::codecs::png::PngEncoder::new(&mut file)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    file
}

/// The picture in the PNG file at `path`, which is `width` by `height`.
fn picture(path: &Path, width: u32, height: u32) -> image::RgbImage {
    let picture = image::open(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .to_rgb8();
    assert_eq!(picture.dimensions(), (width, height), "{}", path.display());
    picture
}

/// Each place where `picture` shows `part`, every channel within [`STEPS`], with the largest difference of a channel
/// there.
fn find(picture: &image::RgbImage, part: &image::RgbImage) -> Vec<(u32, u32, u8)> {
    let (width, height) = part.dimensions();
    let (across, down) = picture.dimensions();
    if width > across || height > down {
        return Vec::new();
    }
    (0..=down - height)
        .flat_map(|y| (0..=across - width).map(move |x| (x, y)))
        .filter_map(|(x, y)| off_by(picture, part, x, y).map(|worst| (x, y, worst)))
        .collect()
}

/// The largest difference of a channel between `part` and the place of `picture` at `x`, `y`; `None` as soon as one
/// is past [`STEPS`].
fn off_by(picture: &image::RgbImage, part: &image::RgbImage, x: u32, y: u32) -> Option<u8> {
    let mut worst = 0;
    for (dx, dy, pixel) in part.enumerate_pixels() {
        let there = picture.get_pixel(x + dx, y + dy);
        for (ours, theirs) in pixel.0.iter().zip(there.0) {
            let off = ours.abs_diff(theirs);
            if off > STEPS {
                return None;
            }
            worst = worst.max(off);
        }
    }
    Some(worst)
}

/// Checks that `picture`, of the board of the test below, shows `before` and `after` side by side at their own size,
/// each where its half of the row starts, with text above them, on the dark theme's ground; and says on stderr where
/// they are and how far their pixels are off.
fn shows_the_two_up(picture: &image::RgbImage, before: &image::RgbImage, after: &image::RgbImage) {
    let width = picture.width();
    let (left, right) = (find(picture, before), find(picture, after));
    assert_eq!(left.len(), 1, "{width} wide: before at {left:?}");
    assert_eq!(right.len(), 1, "{width} wide: after at {right:?}");
    let ((left_x, left_y, left_off), (right_x, right_y, right_off)) = (left[0], right[0]);
    eprintln!(
        "{width} wide: before at ({left_x}, {left_y}), after at ({right_x}, {right_y}); their pixels at most \
         {left_off} and {right_off} steps off"
    );
    assert_eq!(left_y, right_y, "side by side");
    // The panel's margin and egui's spacing are 8 points, 8 pixels at the scale of a canvas without a window: two
    // cells of equal weight, 8 apart.
    assert_eq!(left_x, 8);
    assert_eq!(right_x, 8 + (width - 3 * 8) / 2 + 8);
    let ground = picture.get_pixel(width - 1, picture.height() - 1);
    assert!(
        ground.0.iter().all(|channel| channel.abs_diff(27) <= STEPS),
        "the ground is {ground:?}, not the dark theme's panel"
    );
    let text = (0..left_y)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            picture
                .get_pixel(x, y)
                .0
                .iter()
                .any(|&channel| channel > 120)
        })
        .count();
    assert!(text > 200, "{text} light pixels above the images: no text?");
}

/// Where this machine keeps the goldens. Git ignores the directory, and a golden is never committed (owner,
/// 2026-12-10).
fn goldens() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

/// Holds `picture` against its golden `name`: with `CANVAS_GOLDEN=bless` it becomes the golden; without, it is
/// checked against the golden there is, and the numbers are said on stderr. A picture too far off is kept beside its
/// golden as `<name>.drift.png`, to be looked at, and what is wrong is given back; a drift kept from an earlier check
/// goes once the picture matches again. With no golden there is nothing to check.
fn against_golden(name: &str, picture: &image::RgbImage) -> Option<String> {
    let golden = goldens().join(format!("{name}.png"));
    let drift = goldens().join(format!("{name}.drift.png"));
    if std::env::var_os("CANVAS_GOLDEN").is_some_and(|value| value == "bless") {
        fs::create_dir_all(goldens()).unwrap();
        picture.save(&golden).unwrap();
        // INTENTIONAL: usually there is no drift to remove.
        let _ = fs::remove_file(&drift);
        eprintln!("golden {name}: blessed, {}", golden.display());
        return None;
    }
    if !golden.exists() {
        eprintln!(
            "golden {name}: none at {}; bless one with CANVAS_GOLDEN=bless, on the tree as it was before a change",
            golden.display()
        );
        return None;
    }
    // A golden that is there but cannot be read, as one an interrupted bless left, fails rather than passes unseen.
    let blessed = match image::open(&golden) {
        Ok(blessed) => blessed.to_rgb8(),
        Err(error) => {
            return Some(format!(
                "golden {name}: {} cannot be read ({error}): bless again",
                golden.display()
            ));
        }
    };
    if blessed.dimensions() != picture.dimensions() {
        picture.save(&drift).unwrap();
        return Some(format!(
            "golden {name}: blessed at {:?}, the picture is {:?}, kept as {}: bless again",
            blessed.dimensions(),
            picture.dimensions(),
            drift.display()
        ));
    }
    let (mut past, mut worst) = (0_u32, 0_u8);
    for (ours, theirs) in picture.pixels().zip(blessed.pixels()) {
        let off = ours
            .0
            .iter()
            .zip(theirs.0)
            .map(|(ours, theirs)| ours.abs_diff(theirs))
            .max()
            .unwrap_or(0);
        worst = worst.max(off);
        past += u32::from(off > STEPS);
    }
    let share = f64::from(past) / f64::from(picture.width() * picture.height());
    eprintln!(
        "golden {name}: {past} pixels past {STEPS} steps ({:.3} %), the worst channel {worst} steps off",
        share * 100.0
    );
    if share <= GOLDEN_SHARE {
        // INTENTIONAL: usually there is no drift to remove.
        let _ = fs::remove_file(&drift);
        return None;
    }
    picture.save(&drift).unwrap();
    Some(format!(
        "golden {name}: {:.3} % of its pixels are past {STEPS} steps, more than {:.1} %: look at {} beside {}, and \
         bless again only if the change was meant",
        share * 100.0,
        GOLDEN_SHARE * 100.0,
        drift.display(),
        golden.display()
    ))
}

#[test]
fn snapshots_of_a_canvas_that_renders_without_a_window_show_its_board_pixel_for_pixel() {
    let place = Place::rendering("pictures");
    place.watch(pid(result(&place.run(&["start"]))));
    let (before, after) = (noise(96, 64, 1), noise(96, 64, 2));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("before.png"), png_of(&before)).unwrap();
    fs::write(file("after.png"), png_of(&after)).unwrap();
    let document = json!({
        "title": "Pictures",
        "items": [
            {"id": "intro", "content": {"kind": "markdown", "markdown": "# Before and after\n\nTwo images in a row, then a table and a note."}},
            {"id": "before", "title": "Before", "content": {"kind": "image", "file": path("before.png"), "alt": "noise"}},
            {"id": "after", "title": "After", "content": {"kind": "image", "file": path("after.png"), "alt": "other noise"}},
            {"id": "numbers", "content": {"kind": "table", "columns": ["kind", "count"], "rows": [["image", 2], ["table", 1]]}},
            {"id": "note", "content": {"kind": "text", "text": "A note under the row."}}
        ],
        "layout": {"column": [
            {"item": "intro"},
            {"row": [{"item": "before"}, {"item": "after"}]},
            {"item": "numbers"},
            {"item": "note"}
        ]}
    });
    fs::write(file("pictures.json"), document.to_string()).unwrap();

    // The board goes up and is looked at in one command. Without a window, and with no size asked for, the picture
    // is 1280x800.
    let applied = place.run(&[
        "board",
        "apply",
        "pictures",
        "--file",
        &path("pictures.json"),
        "--snapshot",
        &path("board.png"),
        "--session",
        "s1",
    ]);
    let made = result(&applied);
    assert_eq!(made["revision"], 1, "{made}");
    assert_eq!(made["snapshot"]["ok"], true, "{made}");
    assert_eq!(
        (
            &made["snapshot"]["result"]["width"],
            &made["snapshot"]["result"]["height"],
            &made["snapshot"]["result"]["revision"]
        ),
        (&json!(1280), &json!(800), &json!(1)),
        "{made}"
    );
    let board = picture(&file("board.png"), 1280, 800);
    shows_the_two_up(&board, &before, &after);

    // At a size of its own, and one item alone across its picture, under its title.
    let small = place.run(&[
        "snapshot",
        "pictures",
        "--out",
        &path("small.png"),
        "--size",
        "640x400",
        "--session",
        "s1",
    ]);
    assert_eq!(result(&small)["revision"], 1);
    let small = picture(&file("small.png"), 640, 400);
    shows_the_two_up(&small, &before, &after);
    let alone = place.run(&[
        "snapshot",
        "pictures",
        "--item",
        "after",
        "--out",
        &path("alone.png"),
        "--size",
        "320x200",
        "--session",
        "s1",
    ]);
    assert_eq!(result(&alone)["width"], 320);
    let alone = picture(&file("alone.png"), 320, 200);
    let found = find(&alone, &after);
    assert_eq!(found.len(), 1, "after alone at {found:?}");
    assert_eq!(found[0].0, 8);
    assert!(found[0].1 > 8, "under its title: {found:?}");
    assert!(find(&alone, &before).is_empty());

    // A patch is looked at in the same command too, and the picture shows the new revision.
    fs::write(
        file("patch.json"),
        r#"[{"set": {"item": "after", "caption": "The same noise, captioned"}}]"#,
    )
    .unwrap();
    let patched = place.run(&[
        "board",
        "patch",
        "pictures",
        "--file",
        &path("patch.json"),
        "--snapshot",
        &path("patched.png"),
        "--session",
        "s1",
    ]);
    let made = result(&patched);
    assert_eq!(made["revision"], 2, "{made}");
    assert_eq!(made["snapshot"]["result"]["revision"], 2, "{made}");
    let patched = picture(&file("patched.png"), 1280, 800);
    shows_the_two_up(&patched, &before, &after);
    // Not `assert_ne!`, which would print both pictures, a million pixels each.
    assert!(patched != board, "the caption does not show");

    // Controls show their values as they stand: the box the stand-in ticked and the text it typed show in the next
    // picture, and a picture of values that did not change shows as the one before.
    let controls = json!({
        "title": "Controls",
        "items": [
            {"id": "loop", "content": {"kind": "toggle", "label": "Loop", "value": "looped"}},
            {"id": "level", "content": {"kind": "slider", "label": "Level", "value": "level", "min": 0, "max": 100}},
            {"id": "notes", "content": {"kind": "field", "value": "notes", "placeholder": "Notes"}}
        ],
        "state": {"looped": false, "level": 20, "notes": ""}
    });
    fs::write(file("controls.json"), controls.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "controls",
        "--file",
        &path("controls.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);
    let shot = |name: &str| {
        let taken = place.run(&[
            "snapshot",
            "controls",
            "--out",
            &path(name),
            "--size",
            "320x200",
            "--session",
            "s1",
        ]);
        assert_eq!(result(&taken)["revision"], 1);
        picture(&file(name), 320, 200)
    };
    let unset = shot("controls.png");
    let again = shot("controls-again.png");
    let values = stand_in(
        &place,
        "controls",
        json!([{"click": "loop"}, {"click": "notes"}, {"type": "hello"}]),
    );
    assert_eq!(
        values,
        json!({"looped": true, "level": 20, "notes": "hello"})
    );
    let set = shot("controls-set.png");
    let differ = |one: &image::RgbImage, other: &image::RgbImage| {
        one.pixels()
            .zip(other.pixels())
            .filter(|(ours, theirs)| {
                ours.0
                    .iter()
                    .zip(theirs.0)
                    .any(|(ours, theirs)| ours.abs_diff(theirs) > STEPS)
            })
            .count()
    };
    let (same, changed) = (differ(&unset, &again), differ(&unset, &set));
    assert!(
        changed > 50 && same * 10 < changed,
        "{same} pixels differ between two pictures of the same values, {changed} once they changed"
    );

    // Every golden is checked before any drift fails the test, so that each one's numbers are said.
    let drifted: Vec<String> = [("board-640x400", &small), ("item-320x200", &alone)]
        .into_iter()
        .filter_map(|(name, picture)| against_golden(name, picture))
        .collect();
    assert!(drifted.is_empty(), "{}", drifted.join("\n"));
}

/// A GLB of a cube a metre a side round the origin, made here, so that no binary file is kept with the tests: 24
/// corners, four a face, each with its face's normal, 12 triangles, and the one material `material`, a glTF material
/// object; with `used`, the extensions it uses, as `extensionsUsed`.
fn cube_glb(material: &Value, used: &[&str]) -> Vec<u8> {
    cube_glb_of(material, used, None)
}

/// A cube's GLB as [`cube_glb`] makes it, and when `texture` gives an image's bytes and its media type, its corners
/// with texture coordinates, each face the whole image, and the image in its buffer as `images[0]`, which `textures[0]`
/// shows.
fn cube_glb_of(material: &Value, used: &[&str], texture: Option<(&[u8], &str)>) -> Vec<u8> {
    let (json, bin) = cube_parts(
        material,
        used,
        texture.map(|(bytes, media)| Texture::Held(bytes, media)),
    );
    glb_of(&json, bin)
}

/// Where a cube's texture is ([`cube_parts`]).
enum Texture<'a> {
    /// In its buffer: the image's bytes and its media type.
    Held(&'a [u8], &'a str),
    /// In a file beside the model, by the `uri` given.
    Named(&'a str),
}

/// A cube's JSON and its buffer, as [`cube_glb_of`] packs them, its texture where `texture` says.
fn cube_parts(material: &Value, used: &[&str], texture: Option<Texture<'_>>) -> (Value, Vec<u8>) {
    // Each face's normal and two axes along it, the second turning from the first toward the normal's side.
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
    ];
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    let mut coordinates = Vec::new();
    for (face, (normal, u, v)) in faces.iter().enumerate() {
        for (du, dv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            for axis in 0..3 {
                let at: f32 = 0.5 * (normal[axis] + du * u[axis] + dv * v[axis]);
                positions.extend_from_slice(&at.to_le_bytes());
                normals.extend_from_slice(&normal[axis].to_le_bytes());
            }
            for along in [du, dv] {
                let at: f32 = (along + 1.0) / 2.0;
                coordinates.extend_from_slice(&at.to_le_bytes());
            }
        }
        let first = u16::try_from(face * 4).unwrap();
        for corner in [0, 1, 2, 0, 2, 3] {
            indices.extend_from_slice(&(first + corner).to_le_bytes());
        }
    }
    let mut bin = [positions.as_slice(), &normals, &indices].concat();
    let mut json = json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": used,
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2, "material": 0}]}],
        "materials": [material],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3",
             "min": [-0.5, -0.5, -0.5], "max": [0.5, 0.5, 0.5]},
            {"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5123, "count": 36, "type": "SCALAR"}
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 288, "target": 34962},
            {"buffer": 0, "byteOffset": 288, "byteLength": 288, "target": 34962},
            {"buffer": 0, "byteOffset": 576, "byteLength": 72, "target": 34963}
        ],
        "buffers": [{"byteLength": bin.len()}]
    });
    if let Some(texture) = texture {
        let mut view = |bytes: &[u8], json: &mut Value| {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            json["bufferViews"]
                .as_array_mut()
                .unwrap()
                .push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
            bin.extend_from_slice(bytes);
        };
        view(&coordinates, &mut json);
        let images = match texture {
            Texture::Held(image, media) => {
                view(image, &mut json);
                json!([{"bufferView": 4, "mimeType": media}])
            }
            Texture::Named(uri) => json!([{"uri": uri}]),
        };
        json["images"] = images;
        json["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bufferView": 3, "componentType": 5126, "count": 24, "type": "VEC2"}));
        json["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = json!(3);
        json["textures"] = json!([{"source": 0}]);
        json["buffers"][0]["byteLength"] = json!(bin.len());
    }
    (json, bin)
}

/// The GLB of a glTF's `json` and its buffer `bin`, each chunk padded to four bytes.
fn glb_of(json: &Value, mut bin: Vec<u8>) -> Vec<u8> {
    let mut text = json.to_string().into_bytes();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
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

/// Keeps `bytes` in the canvas's store, as `canvas content put` does, and gives back their hash.
fn put_content(place: &Place, bytes: Vec<u8>) -> String {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::ContentPut {
            bytes: symbios_canvas_protocol::Bytes(bytes),
        },
    );
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result["hash"].as_str().unwrap().to_owned(),
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

/// The box of the pixels of `picture` within [`STEPS`] of `colour`, `[x, y, w, h]`.
fn box_of(picture: &image::RgbImage, colour: [u8; 3]) -> Option<[u32; 4]> {
    let mut found: Option<[u32; 4]> = None;
    for (x, y, pixel) in picture.enumerate_pixels() {
        if near(pixel.0, colour) {
            let [left, top, right, bottom] = found.unwrap_or([x, y, x, y]);
            found = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
        }
    }
    found.map(|[left, top, right, bottom]| [left, top, right - left + 1, bottom - top + 1])
}

/// Whether `pixel` is `colour`, every channel within [`STEPS`].
fn near(pixel: [u8; 3], colour: [u8; 3]) -> bool {
    pixel
        .iter()
        .zip(colour)
        .all(|(got, want)| got.abs_diff(want) <= STEPS)
}

/// What an unlit #808080 reads back as through the default tonemapping of a scene's camera, TonyMcMapface: #7b7b7b.
const TONY_MID_GREY: [u8; 3] = [123, 123, 123];

/// The background of the scenes of the test below: no colour egui's dark theme draws.
const SCENE_GROUND: [u8; 3] = [0x20, 0x30, 0x40];

#[test]
fn a_scene_renders_its_models_into_its_panel_and_its_snapshot_alone_matches_its_place_on_the_board()
{
    let place = Place::rendering("scene");
    place.watch(pid(result(&place.run(&["start"]))));
    let lit = put_content(
        &place,
        cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0], "metallicFactor": 0.0,
                    "roughnessFactor": 0.6}}),
            &[],
        ),
    );
    // #808080 in sRGB, linear as glTF gives a colour.
    let grey = ((128.0_f64 / 255.0 + 0.055) / 1.055).powf(2.4);
    let flat = put_content(
        &place,
        cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [grey, grey, grey, 1.0]},
                    "extensions": {"KHR_materials_unlit": {}}}),
            &["KHR_materials_unlit"],
        ),
    );
    let background = format!(
        "#{:02x}{:02x}{:02x}",
        SCENE_GROUND[0], SCENE_GROUND[1], SCENE_GROUND[2]
    );
    let document = json!({
        "title": "Scenes",
        "items": [
            {"id": "intro", "content": {"kind": "markdown", "markdown": "# Two cubes\n\nOne lit, one unlit."}},
            // No ground, which would hide the background that finds the panels.
            {"id": "lit", "content": {"kind": "scene", "size": [320, 200], "background": background,
                "ground": false, "nodes": [{"model": lit, "turn": 20}]}},
            {"id": "flat", "content": {"kind": "scene", "size": [160, 100], "background": background,
                "ground": false, "nodes": [{"model": flat}],
                "camera": {"yaw": 0, "pitch": 0, "distance": 3, "target": [0, 0, 0]}}},
            {"id": "note", "content": {"kind": "text", "text": "A note under the scenes."}}
        ]
    });
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("scenes.json"), document.to_string()).unwrap();
    // The first picture with a scene compiles the pipelines of 3D on this GPU: how long it takes is said.
    let asked = Instant::now();
    let applied = place.run(&[
        "board",
        "apply",
        "scenes",
        "--file",
        &path("scenes.json"),
        "--snapshot",
        &path("board.png"),
        "--session",
        "s1",
    ]);
    let made = result(&applied);
    assert_eq!(made["snapshot"]["ok"], true, "{made}");
    eprintln!(
        "the first picture with a scene took {} ms from the apply",
        asked.elapsed().as_millis()
    );
    let board = picture(&file("board.png"), 1280, 800);
    // The scene is held with its model's facts and the bounds of what it shows.
    let got = result(&place.run(&["board", "get", "scenes", "--session", "s1"])).clone();
    let held = got["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "lit")
        .unwrap()["content"]
        .clone();
    assert_eq!(held["models"][&lit]["triangles"], 12, "{held}");
    assert_eq!(held["models"][&lit]["format"], "glb", "{held}");

    // The item alone at its size, found in the board's picture where its panel is, every pixel within two steps.
    let asked = Instant::now();
    let alone = place.run(&[
        "snapshot",
        "scenes",
        "--item",
        "lit",
        "--out",
        &path("lit.png"),
        "--size",
        "400x260",
        "--session",
        "s1",
    ]);
    assert!(alone.is_ok(), "{:?}", alone.answer());
    eprintln!(
        "a picture of the scene alone took {} ms",
        asked.elapsed().as_millis()
    );
    let alone = picture(&file("lit.png"), 400, 260);
    let [x, y, width, height] = box_of(&alone, SCENE_GROUND).expect("the scene's background shows");
    assert_eq!((width, height), (320, 200), "the panel at {x}, {y}");
    let panel = image::imageops::crop_imm(&alone, x, y, width, height).to_image();
    let found = find(&board, &panel);
    assert_eq!(
        found.len(),
        1,
        "the panel alone in the board's picture at {found:?}"
    );
    eprintln!(
        "the scene alone matches its place on the board at ({}, {}), at most {} steps off",
        found[0].0, found[0].1, found[0].2
    );
    // The lit cube shows: a good share of the panel is not its background.
    let drawn = panel
        .pixels()
        .filter(|pixel| !near(pixel.0, SCENE_GROUND))
        .count();
    assert!(
        drawn > 4_000 && drawn < 40_000,
        "{drawn} of the panel's 64,000 pixels are the cube's"
    );

    // An unlit #808080 reads back as the default tonemapping, TonyMcMapface, gives it, #7b7b7b, through the scene's
    // image in sRGB and egui. The path itself keeps the colour: with no tonemapping the same cube reads back #808080
    // (measured 2026-12-13, canvas #22). A path that lost its sRGB would be dozens of steps off either way.
    let flat_alone = place.run(&[
        "snapshot",
        "scenes",
        "--item",
        "flat",
        "--out",
        &path("flat.png"),
        "--size",
        "200x140",
        "--session",
        "s1",
    ]);
    assert!(flat_alone.is_ok(), "{:?}", flat_alone.answer());
    let flat_alone = picture(&file("flat.png"), 200, 140);
    let [x, y, width, height] =
        box_of(&flat_alone, SCENE_GROUND).expect("the scene's background shows");
    assert_eq!((width, height), (160, 100), "the panel at {x}, {y}");
    let centre = flat_alone.get_pixel(x + width / 2, y + height / 2).0;
    eprintln!("an unlit #808080 reads back as {centre:?}");
    for dy in 0..9 {
        for dx in 0..9 {
            let pixel = flat_alone
                .get_pixel(x + width / 2 - 4 + dx, y + height / 2 - 4 + dy)
                .0;
            assert!(
                near(pixel, TONY_MID_GREY),
                "{pixel:?} at the centre of the unlit cube"
            );
        }
    }
}

/// The picture of the scene `item` of board `board` alone, in a snapshot 40 pixels wider and higher than its panel of
/// `width` by `height`, and the place of the panel in it, `[x, y, w, h]`, found by its background, [`SCENE_GROUND`].
fn scene_alone(
    place: &Place,
    board: &str,
    item: &str,
    width: u32,
    height: u32,
) -> (image::RgbImage, [u32; 4]) {
    let path = place.dir.join(format!("{item}.png"));
    let size = format!("{}x{}", width + 40, height + 40);
    let alone = place.run(&[
        "snapshot",
        board,
        "--item",
        item,
        "--out",
        path.to_str().unwrap(),
        "--size",
        &size,
        "--session",
        "s1",
    ]);
    assert!(alone.is_ok(), "{item}: {:?}", alone.answer());
    let shot = picture(&path, width + 40, height + 40);
    let found = box_of(&shot, SCENE_GROUND)
        .unwrap_or_else(|| panic!("{item}: the scene's background shows"));
    assert_eq!(
        (found[2], found[3]),
        (width, height),
        "{item}: the panel at {found:?}"
    );
    (shot, found)
}

/// The mean of the channels of the 5 by 5 pixels of `picture` round `(x, y)`.
fn mean_round(picture: &image::RgbImage, x: u32, y: u32) -> f64 {
    let mut sum = 0.0;
    for dy in 0..5 {
        for dx in 0..5 {
            let pixel = picture.get_pixel(x + dx - 2, y + dy - 2).0;
            sum += pixel.iter().map(|channel| f64::from(*channel)).sum::<f64>();
        }
    }
    sum / 75.0
}

/// The centre of the pixels of `picture` within [`STEPS`] of `colour`, and their box's width.
fn centre_of_colour(picture: &image::RgbImage, colour: [u8; 3]) -> Option<(u32, u32, u32)> {
    box_of(picture, colour).map(|[x, y, width, height]| (x + width / 2, y + height / 2, width))
}

/// The 3D goldens, held on this machine only, as every golden is: a model lit by the neutral sun on the ground it
/// shades, seen from where the shadows show, and two views that follow the same values, turned by a moment's.
#[test]
fn snapshots_of_3d_views_a_lit_model_on_its_ground_and_two_linked_views_hold_their_goldens() {
    let place = Place::rendering("scene-goldens");
    place.watch(pid(result(&place.run(&["start"]))));
    let surface = |[red, green, blue]: [f64; 3]| {
        let factor = [red, green, blue, 1.0];
        json!({"pbrMetallicRoughness": {"baseColorFactor": factor, "metallicFactor": 0.0}})
    };
    let orange = put_content(&place, cube_glb(&surface([0.8, 0.3, 0.1]), &[]));
    let blue = put_content(&place, cube_glb(&surface([0.2, 0.4, 0.8]), &[]));
    let linked = json!({"yaw": "yaw", "pitch": "pitch", "distance": "distance"});
    // The lit view keeps the camera that frames it, at yaw 30, 60 degrees from the neutral sun's -30: the shadows fall
    // beside what casts them. The linked views start from yaw 150, opposite the sun: the shadows fall toward the camera.
    let document = json!({
        "title": "3D goldens",
        "state": {"yaw": 150, "pitch": 25, "distance": 4},
        "items": [
            {"id": "lit", "content": {"kind": "scene", "size": [320, 240],
                "nodes": [{"model": orange}, {"box": [0.5, 0.5, 0.5], "move": [1, -0.25, 0.6]}]}},
            {"id": "before", "content": {"kind": "scene", "size": [240, 180], "camera": linked,
                "nodes": [{"model": orange}]}},
            {"id": "after", "content": {"kind": "scene", "size": [240, 180], "camera": linked,
                "nodes": [{"model": blue}]}}
        ],
        "layout": {"column": [{"item": "lit"}, {"row": [{"item": "before"}, {"item": "after"}]}]}
    });
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("goldens.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "goldens",
        "--file",
        &path("goldens.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);
    let lit = place.run(&[
        "snapshot",
        "goldens",
        "--item",
        "lit",
        "--out",
        &path("lit.png"),
        "--size",
        "320x240",
        "--session",
        "s1",
    ]);
    assert_eq!(result(&lit)["width"], 320);
    let lit = picture(&file("lit.png"), 320, 240);
    // The two views at a moment of their own, turned to yaw 120, which the board's state does not keep.
    let pair = place.run(&[
        "snapshot",
        "goldens",
        "--out",
        &path("pair.png"),
        "--size",
        "640x480",
        "--state",
        "yaw=120",
        "--session",
        "s1",
    ]);
    assert_eq!(result(&pair)["width"], 640);
    let pair = picture(&file("pair.png"), 640, 480);
    // With no golden, as on CI, each picture still has to show its scenes: many colours, not a blank panel.
    for (name, shot) in [("lit", &lit), ("pair", &pair)] {
        let colours: std::collections::HashSet<[u8; 3]> =
            shot.pixels().map(|pixel| pixel.0).collect();
        assert!(
            colours.len() > 100,
            "{name} shows {} colours",
            colours.len()
        );
    }
    // Every golden is checked before any drift fails the test, so that each one's numbers are said.
    let drifted: Vec<String> = [("scene-lit-320x240", &lit), ("scene-pair-640x480", &pair)]
        .into_iter()
        .filter_map(|(name, picture)| against_golden(name, picture))
        .collect();
    assert!(drifted.is_empty(), "{}", drifted.join("\n"));
}

/// The goldens of what the Symbios family's engines grow (M6), held on this machine only, as every golden is: two
/// avatars side by side, one rolled as it rests and one happy in the middle of a greeting (canvas #27); a plant and a
/// building, each from its grammar (#28); and a generated terrain beside a textured plane and sphere (#29). Each view
/// waits for its nodes to grow before its picture is taken, as it waits for a model to load.
#[cfg(all(
    feature = "avatar",
    feature = "lsystem",
    feature = "shape",
    feature = "ground",
    feature = "texture"
))]
#[test]
fn snapshots_of_grown_content_avatars_a_plant_a_building_a_terrain_and_textures_hold_their_goldens()
{
    let place = Place::rendering("grown-goldens");
    place.watch(pid(result(&place.run(&["start"]))));
    let camera = |yaw: i32, pitch: i32, distance: f64, y: f64| json!({"yaw": yaw, "pitch": pitch, "distance": distance, "target": [0, y, 0]});
    // A tree of the turtle's own symbols, its trunk and branches thinner as they go, a leaf pair at each branch's step,
    // each leaf a tube of its own in the leaf material, which `f(0)` starts;
    // and the building of symbios-shape's own README, its facade in storeys.
    let tree = "#define a 50\n#define r 137.5\nomega: A(0.1)\n\
        A(w) -> !(w) F(0.35) [&(a) B(w * 0.5)] /(r) [&(a) B(w * 0.5)] /(r) A(w * 0.8)\n\
        B(w) -> !(w) F(0.22) [-(a) ,(1) !(0.1) f(0) F(0.08)] [+(a) ,(1) !(0.1) f(0) F(0.08)] /(r) B(w * 0.8)";
    let house = "attr Floors = 4\n\
        Lot --> Extrude(Floors * 3.2) Split(Y) { 3: Ground | ~1: Body | 2: Roof }\n\
        Body --> Comp(Faces) { Side: Facade }\n\
        Facade --> Repeat(Y, 3.2) { Storey }\n\
        Storey --> Split(X) { 1: Corner | { 0.6: Pier | ~1: Bay }* | 1: Corner }\n\
        Bay --> when(scope.x < 1.1): Wall | else: Pick(\"win\") { 70% WinA | 30% WinB }\n\
        Roof --> Roof(Gable, height=2.5, ridge=X) { Slope: Tiles | GableEnd: Wall }";
    let document = json!({
        "title": "Grown goldens",
        "items": [
            {"id": "avatars", "content": {"kind": "scene", "size": [320, 240], "camera": camera(20, 15, 4.5, 0.9),
                "nodes": [
                    {"avatar": {"seed": 7}, "move": [-0.6, 0, 0]},
                    {"avatar": {"seed": 11, "face": "happy", "pose": {"name": "Greeting", "at": 0.5}},
                     "move": [0.6, 0, 0], "turn": -20}
                ]}},
            {"id": "plant", "content": {"kind": "scene", "size": [240, 240], "camera": camera(30, 10, 4.5, 1.1),
                "nodes": [{"plant": {"source": tree, "steps": 6}}]}},
            {"id": "building", "content": {"kind": "scene", "size": [240, 240], "camera": camera(35, 12, 34.0, 6.5),
                "nodes": [{"building": {"rules": house, "lot": [12, 8], "seed": 2}}]}},
            {"id": "ground", "content": {"kind": "scene", "size": [320, 240], "camera": camera(30, 30, 13.0, 0.0),
                "ground": false,
                "nodes": [
                    {"terrain": {"size": 33, "height": 1.5, "noise": "fbm", "seed": 3}, "move": [-2.5, 0, 0],
                     "texture": {"config": {"$type": "Ground"}, "seed": 4, "size": 64, "repeat": 3}},
                    {"plane": [3, 3], "move": [2.5, 0, 0],
                     "texture": {"config": {"$type": "Brick"}, "seed": 5, "size": 64, "repeat": 2}},
                    {"sphere": 0.8, "move": [2.5, 1, 0],
                     "texture": {"config": {"$type": "Marble"}, "seed": 9, "size": 64}}
                ]}}
        ]
    });
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("grown.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "grown",
        "--file",
        &path("grown.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let mut drifted = Vec::new();
    for (item, (width, height)) in [
        ("avatars", (320, 240)),
        ("plant", (240, 240)),
        ("building", (240, 240)),
        ("ground", (320, 240)),
    ] {
        let out = format!("{item}.png");
        let shot = place.run(&[
            "snapshot",
            "grown",
            "--item",
            item,
            "--out",
            &path(&out),
            "--size",
            &format!("{width}x{height}"),
            "--session",
            "s1",
        ]);
        assert_eq!(result(&shot)["width"], width, "{item}: {:?}", shot.answer());
        let shot = picture(&file(&out), width, height);
        // With no golden, as on CI, each picture still has to show what grew: many colours, not a blank panel.
        let colours: std::collections::HashSet<[u8; 3]> =
            shot.pixels().map(|pixel| pixel.0).collect();
        assert!(
            colours.len() > 100,
            "{item} shows {} colours",
            colours.len()
        );
        if let Some(drift) = against_golden(&format!("grown-{item}-{width}x{height}"), &shot) {
            drifted.push(drift);
        }
    }
    assert!(drifted.is_empty(), "{}", drifted.join("\n"));
}

/// A click on a scene, and a note at a point of one (canvas #23): the stand-in's click at the middle of a view of a box
/// runs the item's `do`, whose `send` carries the point hit, its node, the point in the node's space and the normal;
/// and the note the agent writes there is a pin over the box in a snapshot, and none in a snapshot from behind the box.
#[test]
fn a_click_on_a_scene_sends_the_point_it_picked_and_a_note_there_is_a_pin_unless_the_box_stands_in_front()
 {
    let place = Place::rendering("scene-picks");
    place.watch(pid(result(&place.run(&["start"]))));
    const RED: [u8; 3] = [0xc0, 0x30, 0x30];
    let document = json!({
        "title": "Picks",
        "state": {"yaw": 0},
        "items": [{"id": "stage", "do": [{"send": "spot"}], "content": {"kind": "scene", "size": [320, 200],
            "background": "#203040", "ground": false, "tonemapping": false,
            "camera": {"yaw": "yaw", "pitch": 0, "distance": 6, "target": [0, 0, 0]},
            "nodes": [{"id": "crate", "box": [1, 1, 1], "color": "#c03030", "unlit": true}]}}]
    });
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("picks.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "picks",
        "--file",
        &path("picks.json"),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    // The stand-in's page draws the scene on a stage of its own: until the stage has built it, a click is refused,
    // and runs nothing.
    let until = Instant::now() + Duration::from_secs(30);
    let mut refused = 0;
    loop {
        let call = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::StandIn {
                board: Id::new("picks").unwrap(),
                input: serde_json::from_value(json!([{"click": "stage"}])).unwrap(),
                size: None,
            },
        );
        match client::call(&place.socket(), &call).unwrap().answer {
            Answer::Done(_) => break,
            Answer::Failed(failure) => {
                assert!(
                    failure.code == Code::BadRequest
                        && failure.message.contains("not ready to pick yet"),
                    "{failure:?}"
                );
                assert!(Instant::now() < until, "the stand-in's stage is built");
                refused += 1;
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    eprintln!("the click was refused {refused} times while the stage built");
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let sends: Vec<&Value> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .collect();
    assert_eq!(sends.len(), 1, "one click, one send: {events}");
    assert_eq!(sends[0]["by"], "stand_in", "{events}");
    let send = &sends[0]["payload"];
    assert_eq!(
        (&send["what"], &send["item"]),
        (&json!("spot"), &json!("stage")),
        "{send}"
    );
    assert_eq!(
        send["point"],
        json!([0.0, 0.0, 0.5]),
        "the box's front face: {send}"
    );
    assert_eq!(send["node"], "crate", "{send}");
    assert_eq!(send["at"], json!([0.0, 0.0, 0.5]), "{send}");
    assert_eq!(send["normal"], json!([0.0, 0.0, 1.0]), "{send}");
    assert!(
        send.get("mesh").is_none(),
        "a solid is no model's mesh: {send}"
    );

    // The agent's note at the middle of the box's front face, in the box's space.
    fs::write(file("note.txt"), "This face.").unwrap();
    let noted = place.run(&[
        "note",
        "add",
        "picks",
        "--item",
        "stage",
        "--at",
        "0,0,0.5",
        "--node",
        "crate",
        "--file",
        &path("note.txt"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&noted)["note"], 1, "{:?}", noted.answer());
    let listed = result(&place.run(&["note", "list", "picks", "--session", "s1"]))["notes"].clone();
    assert_eq!(listed[0]["at"], json!([0.0, 0.0, 0.5]), "{listed}");
    assert_eq!(listed[0]["node"], "crate", "{listed}");
    let shot = |name: &str, yaw: &str| {
        let taken = place.run(&[
            "snapshot",
            "picks",
            "--item",
            "stage",
            "--out",
            &path(name),
            "--size",
            "320x200",
            "--state",
            &format!("yaw={yaw}"),
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        picture(&file(name), 320, 200)
    };
    // From the front, the pin over the middle of the box; from behind, where the box stands in front of the point,
    // none.
    let front = shot("front.png", "0");
    let behind = shot("behind.png", "180");
    let (x, y, _) = centre_of_colour(&front, RED).expect("the box shows from the front");
    let (from_front, from_behind) = (
        accent_near(&front, (x, y), 7),
        accent_near(&behind, (x, y), 7),
    );
    eprintln!(
        "accent pixels round the box's middle: {from_front} from the front, {from_behind} from behind"
    );
    assert!(
        from_front > 40,
        "{from_front} accent pixels round the pin from the front"
    );
    assert!(
        centre_of_colour(&behind, RED).is_some(),
        "the box shows from behind"
    );
    assert!(
        from_behind < 10,
        "{from_behind} accent pixels where the hidden pin would be"
    );
}

/// Runs the stand-in's `input` on `board` of session s1 until the page's views are ready to pick (canvas #23): a step
/// on a scene before then is refused, and runs nothing.
fn stand_in_once_ready(place: &Place, board: &str, input: Value) {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let call = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::StandIn {
                board: Id::new(board).unwrap(),
                input: serde_json::from_value(input.clone()).unwrap(),
                size: None,
            },
        );
        match client::call(&place.socket(), &call).unwrap().answer {
            Answer::Done(_) => return,
            Answer::Failed(failure) => {
                assert!(
                    failure.code == Code::BadRequest
                        && failure.message.contains("not ready to pick yet"),
                    "{failure:?}"
                );
                assert!(Instant::now() < until, "the stand-in's stage is built");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// A click from inside a model (canvas #23's critic): a single-sided material, glTF's default, has its back faces
/// culled, so the view from inside shows none of the model and a click there picks nothing of it; a double-sided one
/// shows its far face, and a click picks it.
#[test]
fn a_click_from_inside_a_single_sided_model_picks_nothing_as_the_view_shows_nothing_and_inside_a_double_sided_one_its_face()
 {
    let place = Place::rendering("scene-inside");
    place.watch(pid(result(&place.run(&["start"]))));
    let grey = ((128.0_f64 / 255.0 + 0.055) / 1.055).powf(2.4);
    let model = |double_sided: bool| {
        put_content(
            &place,
            cube_glb(
                &json!({"pbrMetallicRoughness": {"baseColorFactor": [grey, grey, grey, 1.0]},
                        "doubleSided": double_sided, "extensions": {"KHR_materials_unlit": {}}}),
                &["KHR_materials_unlit"],
            ),
        )
    };
    let (single, double) = (model(false), model(true));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    let scene = |id: &str, model: &str| {
        json!({"id": id, "do": [{"send": id}], "content": {"kind": "scene", "size": [320, 200],
            "background": "#203040", "ground": false, "tonemapping": false,
            "camera": {"yaw": 0, "pitch": 0, "distance": 0.3, "target": [0, 0, 0]},
            "nodes": [{"id": "m", "model": model}]}})
    };
    let document = json!({"title": "Inside", "layout": {"column": [{"item": "single"}, {"item": "double"}]},
        "items": [scene("single", &single), scene("double", &double)]});
    fs::write(file("inside.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "inside",
        "--file",
        &path("inside.json"),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    stand_in_once_ready(&place, "inside", json!([{"click": "single"}]));
    stand_in_once_ready(&place, "inside", json!([{"click": "double"}]));
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let sent = |what: &str| {
        events
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["kind"] == "send" && event["payload"]["what"] == what)
            .unwrap_or_else(|| panic!("a send of {what}: {events}"))["payload"]
            .clone()
    };
    let (from_single, from_double) = (sent("single"), sent("double"));
    let shot = |item: &str| {
        let out = format!("{item}.png");
        let taken = place.run(&[
            "snapshot",
            "inside",
            "--item",
            item,
            "--out",
            &path(&out),
            "--size",
            "320x200",
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        let picture = picture(&file(&out), 320, 200);
        picture
            .pixels()
            .filter(|pixel| pixel.0.iter().all(|channel| channel.abs_diff(128) <= 1))
            .count()
    };
    let (grey_single, grey_double) = (shot("single"), shot("double"));
    eprintln!(
        "from inside: single-sided {grey_single} grey pixels, {from_single}; double-sided {grey_double}, {from_double}"
    );
    assert_eq!(
        grey_single, 0,
        "the view shows none of a single-sided model from inside"
    );
    assert!(
        from_single.get("point").is_none() && from_single.get("node").is_none(),
        "and a click there picks none of it: {from_single}"
    );
    assert!(
        grey_double > 1000,
        "the view shows the far face of a double-sided one: {grey_double}"
    );
    assert_eq!(
        from_double["point"],
        json!([0.0, 0.0, -0.5]),
        "{from_double}"
    );
    assert_eq!(from_double["node"], "m", "{from_double}");
}

/// The stand-in's `note` step at a spot of a 3D view (canvas #23): the person's note, by the stand-in, at the point of
/// the scene the ray through the spot hits, in the space of the node round it, as the panel of notes puts it; at a spot
/// of the background, the note is on the view as a whole.
#[test]
fn the_stand_ins_note_at_a_spot_of_a_view_is_at_the_point_there_in_its_nodes_space_and_on_the_view_beside_it()
 {
    let place = Place::rendering("scene-stand-in-note");
    place.watch(pid(result(&place.run(&["start"]))));
    let document = json!({"title": "Notes", "items": [{"id": "stage", "content": {"kind": "scene",
        "size": [320, 200], "background": "#203040", "ground": false,
        "camera": {"yaw": 0, "pitch": 0, "distance": 6, "target": [0, 0, 0]},
        "nodes": [{"id": "holder", "move": [0, 0, 0], "group": [{"id": "crate", "box": [1, 1, 1], "scale": 2}]}]}}]});
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(file("notes.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "notes",
        "--file",
        &path("notes.json"),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    stand_in_once_ready(
        &place,
        "notes",
        json!([
            {"note": "This face.", "on": "stage", "at": [0.5, 0.5]},
            {"note": "The sky.", "on": "stage", "at": [0.02, 0.02]}
        ]),
    );
    let listed = result(&place.run(&["note", "list", "notes", "--session", "s1"]))["notes"].clone();
    eprintln!("{listed}");
    let notes = listed.as_array().unwrap();
    assert_eq!(notes.len(), 2, "{listed}");
    assert_eq!(notes[0]["by"], "stand_in", "{listed}");
    assert_eq!(notes[0]["item"], "stage", "{listed}");
    assert_eq!(
        (&notes[0]["at"], &notes[0]["node"]),
        (&json!([0.0, 0.0, 0.5]), &json!("crate")),
        "the box's front face, in its own space, its scale undone: {listed}"
    );
    assert!(
        notes[1].get("at").is_none()
            && notes[1].get("node").is_none()
            && notes[1]["item"] == "stage",
        "on the view as a whole: {listed}"
    );
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let noted: Vec<&Value> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "note")
        .collect();
    assert_eq!(noted.len(), 2, "{events}");
    assert_eq!(noted[0]["by"], "stand_in", "{events}");
    assert_eq!(
        noted[0]["payload"]["at"],
        json!([0.0, 0.0, 0.5]),
        "{events}"
    );
    assert_eq!(noted[0]["payload"]["node"], "crate", "{events}");
}

#[test]
fn a_scenes_solids_lights_ground_and_groups_draw_as_it_says_and_its_lights_reach_no_other_scene() {
    let place = Place::rendering("scene-lit");
    place.watch(pid(result(&place.run(&["start"]))));
    // #808080 in sRGB, linear as glTF gives a colour.
    let grey = ((128.0_f64 / 255.0 + 0.055) / 1.055).powf(2.4);
    let flat = put_content(
        &place,
        cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [grey, grey, grey, 1.0]},
                    "extensions": {"KHR_materials_unlit": {}}}),
            &["KHR_materials_unlit"],
        ),
    );
    let background = format!(
        "#{:02x}{:02x}{:02x}",
        SCENE_GROUND[0], SCENE_GROUND[1], SCENE_GROUND[2]
    );
    let front = json!({"yaw": 0, "pitch": 0, "distance": 4, "target": [0, 0, 0]});
    // From above, a box 1.5 m over the ground: the neutral sun, from yaw -30 and 50 degrees up, throws its shadow to
    // +x and -z, up and right in the picture, about 1.1 m from the box's foot, some 33 pixels up and 19 right.
    let above = json!({"yaw": 0, "pitch": 89, "distance": 8, "target": [0, 0, 0]});
    let raised = json!([{"box": [1, 1, 1], "move": [0, 1.5, 0]}]);
    let scene = |size: [u32; 2], fields: Value| {
        let mut content = json!({"kind": "scene", "size": size, "background": background});
        for (key, value) in fields.as_object().unwrap() {
            content[key] = value.clone();
        }
        content
    };
    let document = json!({
        "title": "Lit scenes",
        "items": [
            {"id": "dark", "content": scene([200, 150], json!({"ground": false, "ambient": 0, "camera": front,
                "background": "#402030", "nodes": [{"sphere": 1}, {"light": "point", "strength": 0}]}))},
            {"id": "exact", "content": scene([160, 100], json!({"tonemapping": false, "ground": false,
                "camera": {"yaw": 0, "pitch": 0, "distance": 3, "target": [0, 0, 0]},
                "nodes": [{"box": [1, 1, 1], "color": "#808080", "unlit": true}]}))},
            {"id": "ball", "content": scene([200, 150], json!({"ground": false,
                "camera": {"yaw": -30, "pitch": 0, "distance": 4, "target": [0, 0, 0]}, "nodes": [{"sphere": 1}]}))},
            {"id": "lamp", "content": scene([200, 150], json!({"ground": false, "ambient": 0, "camera": front,
                "nodes": [{"sphere": 1}, {"light": "point", "move": [0, -3, 0]}]}))},
            {"id": "shade", "content": scene([240, 200], json!({"ground": {"y": 0}, "camera": above,
                "nodes": raised}))},
            {"id": "bare", "content": scene([240, 200], json!({"ground": false, "camera": above, "nodes": raised}))},
            {"id": "group", "content": scene([240, 150], json!({"ground": false, "tonemapping": false,
                "camera": {"yaw": 0, "pitch": 0, "distance": 6, "target": [0, 0, 0]},
                "nodes": [
                    {"box": [1, 1, 1], "move": [-1.2, 0, 0], "color": "#3050c0", "unlit": true},
                    {"group": [{"box": [1, 1, 1], "color": "#c03030", "unlit": true}], "move": [1.2, 0, 0],
                        "scale": 0.5},
                    {"group": [{"group": [{"model": flat, "scale": 0.4}]}], "move": [0, 1.2, 0]}
                ]}))}
        ]
    });
    let file = place.dir.join("lit.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "lit",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    // With no tonemapping, an unlit #808080 reads back #808080, within a step.
    let (exact, [x, y, width, height]) = scene_alone(&place, "lit", "exact", 160, 100);
    for dy in 0..9 {
        for dx in 0..9 {
            let pixel = exact
                .get_pixel(x + width / 2 - 4 + dx, y + height / 2 - 4 + dy)
                .0;
            assert!(
                pixel.iter().all(|channel| channel.abs_diff(128) <= 1),
                "{pixel:?} at the centre of the unlit box drawn without tonemapping"
            );
        }
    }

    // The neutral sun, from 50 degrees up, lights a sphere's upper half: seen from the sun's yaw, its top is brighter
    // than its foot.
    let (ball, [x, y, width, height]) = scene_alone(&place, "lit", "ball", 200, 150);
    let (centre, middle) = (x + width / 2, y + height / 2);
    let (top, foot) = (
        mean_round(&ball, centre, middle - 20),
        mean_round(&ball, centre, middle + 20),
    );
    assert!(
        top > foot + 30.0,
        "the sphere's top {top:.0}, its foot {foot:.0}"
    );

    // A point light under a sphere, and no sun: its foot is lit, and its top, which the neutral sun would light, is
    // dark, as the scene has no ambient light.
    let (lamp, [x, y, width, height]) = scene_alone(&place, "lit", "lamp", 200, 150);
    let (centre, middle) = (x + width / 2, y + height / 2);
    let (top, foot) = (
        mean_round(&lamp, centre, middle - 25),
        mean_round(&lamp, centre, middle + 35),
    );
    assert!(
        foot > 40.0 && top <= 3.0,
        "the sphere's top {top:.0}, its foot {foot:.0}"
    );

    // The same sphere with a light of no strength, first on the board, is dark from top to foot in the board's
    // picture, where every scene's stage lights at once: neither the lamp of the scene above, which stands at the same
    // place in its own stage, nor the neutral sun of the others reaches it. Bevy's GPU clustering of point lights
    // would let the lamp light its foot (canvas #22).
    let board = place.dir.join("board.png");
    let shot = place.run(&[
        "snapshot",
        "lit",
        "--out",
        board.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(shot.is_ok(), "{:?}", shot.answer());
    let dark = picture(&board, 1280, 800);
    let [x, y, width, height] =
        box_of(&dark, [0x40, 0x20, 0x30]).expect("the dark scene's background shows");
    assert_eq!(
        (width, height),
        (200, 150),
        "the dark scene's panel at {x}, {y}"
    );
    let (centre, middle) = (x + width / 2, y + height / 2);
    for dy in 0..81 {
        let pixel = dark.get_pixel(centre, middle - 40 + dy).0;
        assert!(
            near(pixel, [0, 0, 0]),
            "{pixel:?} at {} pixels from the dark sphere's centre",
            i64::from(dy) - 40
        );
    }

    // The ground lies under the raised box, and its shadow falls on it, toward +x and -z; with `ground: false` the
    // background shows where the ground was.
    let (shade, [x, y, width, height]) = scene_alone(&place, "lit", "shade", 240, 200);
    let (centre, middle) = (x + width / 2, y + height / 2);
    let shadow = mean_round(&shade, centre + 19, middle - 33);
    let lit = mean_round(&shade, centre - 19, middle + 33);
    let lit_pixel = shade.get_pixel(centre - 19, middle + 33).0;
    assert!(
        !near(lit_pixel, SCENE_GROUND),
        "the ground shows: {lit_pixel:?}"
    );
    assert!(
        shadow + 40.0 < lit,
        "the box's shadow {shadow:.0}, the lit ground {lit:.0}"
    );
    let (bare, [x, y, width, height]) = scene_alone(&place, "lit", "bare", 240, 200);
    let (centre, middle) = (x + width / 2, y + height / 2);
    for (dx, dy) in [(-19, 33), (19, -33), (-80, 60)] {
        let pixel = bare
            .get_pixel(
                centre.wrapping_add_signed(dx),
                middle.wrapping_add_signed(dy),
            )
            .0;
        assert!(
            near(pixel, SCENE_GROUND),
            "{pixel:?} where the ground was, at {dx}, {dy}"
        );
    }

    // A group's move and scale place what it holds: the red box, in a group 1.2 m right at half its size, shows right
    // and half as wide as the blue one 1.2 m left; the model, two groups deep in one 1.2 m up, shows above.
    let (group, [x, y, width, height]) = scene_alone(&place, "lit", "group", 240, 150);
    let (centre, middle) = (x + width / 2, y + height / 2);
    let (blue_x, blue_y, blue_width) =
        centre_of_colour(&group, [0x30, 0x50, 0xc0]).expect("the blue box shows");
    let (red_x, red_y, red_width) =
        centre_of_colour(&group, [0xc0, 0x30, 0x30]).expect("the red box shows");
    let (_, model_y, _) = centre_of_colour(&group, [128, 128, 128]).expect("the model shows");
    assert!(
        blue_x + 20 < centre
            && red_x > centre + 20
            && blue_y.abs_diff(middle) <= 2
            && red_y.abs_diff(middle) <= 2,
        "the blue box at {blue_x}, {blue_y}, the red at {red_x}, {red_y}, the panel's centre {centre}, {middle}"
    );
    assert!(
        (f64::from(red_width) * 2.0 - f64::from(blue_width)).abs() <= 4.0,
        "the red box {red_width} pixels wide, the blue {blue_width}"
    );
    assert!(
        model_y + 20 < middle,
        "the model at y {model_y}, the panel's middle {middle}"
    );
}

#[test]
fn a_models_own_point_light_lights_its_scene_when_its_node_loads_it_and_no_other_scene() {
    let place = Place::rendering("scene-model-lights");
    place.watch(pid(result(&place.run(&["start"]))));
    // A light grey cube, and before its +z face a red point light of the model's own, 1.5 m from it: a quarter of the
    // neutral lamp, which lights a surface 2 m away as the neutral sun does, so that the tonemapping keeps it red.
    let (mut json, bin) = cube_parts(
        &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.8, 0.8, 1.0], "metallicFactor": 0.0}}),
        &["KHR_lights_punctual"],
        None,
    );
    json["nodes"].as_array_mut().unwrap().push(
        json!({"translation": [0, 0, 2], "extensions": {"KHR_lights_punctual": {"light": 0}}}),
    );
    json["scenes"] = json!([{"nodes": [0, 1]}]);
    json["extensions"] = json!({"KHR_lights_punctual": {"lights": [
        {"type": "point", "color": [1, 0, 0], "intensity": 2500, "range": 20}
    ]}});
    let lamp = put_content(&place, glb_of(&json, bin));
    let front = json!({"yaw": 0, "pitch": 0, "distance": 4, "target": [0, 0, 0]});
    // Both scenes show the same model, one asset, and have no ambient light. The first does not load its lights and
    // holds a light of no strength, so that no neutral sun lights it; the second loads them, which take the neutral
    // sun's place.
    let document = json!({
        "title": "A model's lights",
        "items": [
            {"id": "unlit", "content": {"kind": "scene", "size": [200, 150], "background": "#402030",
                "ground": false, "ambient": 0, "camera": front,
                "nodes": [{"model": lamp}, {"light": "point", "strength": 0}]}},
            {"id": "lit", "content": {"kind": "scene", "size": [200, 150], "background": "#203040",
                "ground": false, "ambient": 0, "camera": front, "nodes": [{"model": lamp, "lights": true}]}}
        ]
    });
    let file = place.dir.join("lights.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "lights",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let got = place.run(&["board", "get", "lights", "--session", "s1"]);
    let facts = &result(&got)["items"][1]["content"]["models"][&lamp];
    assert_eq!(
        (&facts["point_lights"], &facts["entities"]),
        (&json!(1), &json!(4)),
        "its point light, and two nodes, a primitive and a light"
    );
    let board = place.dir.join("board.png");
    let shot = place.run(&[
        "snapshot",
        "lights",
        "--out",
        board.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(shot.is_ok(), "{:?}", shot.answer());
    let board = picture(&board, 1280, 800);
    let centre = |colour: [u8; 3], name: &str| {
        let [x, y, width, height] =
            box_of(&board, colour).unwrap_or_else(|| panic!("the {name} scene's background shows"));
        assert_eq!(
            (width, height),
            (200, 150),
            "the {name} scene's panel at {x}, {y}"
        );
        (x + width / 2, y + height / 2)
    };
    // Where every scene's stage lights at once: the lit cube's face is red, its own light's colour, not the grey the
    // neutral sun would give it ...
    let (x, y) = centre([0x20, 0x30, 0x40], "lit");
    for (dx, dy) in [(0, 0), (-15, -15), (15, 15)] {
        let [red, green, blue] = board
            .get_pixel(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy))
            .0;
        assert!(
            red > 60 && green < red / 3 && blue < red / 3,
            "{:?} on the lit cube's face",
            [red, green, blue]
        );
    }
    // ... and the cube of the scene that does not load them is dark: neither its own instance's light, which the
    // canvas took off, nor the light of the other scene's, which stands at the same place in its own stage, reaches it.
    let (x, y) = centre([0x40, 0x20, 0x30], "unlit");
    for (dx, dy) in [(0, 0), (-15, -15), (15, 15)] {
        let pixel = board
            .get_pixel(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy))
            .0;
        assert!(near(pixel, [0, 0, 0]), "{pixel:?} on the unlit cube's face");
    }
}

/// What an `item_put` of `item` on session `s1`'s board `board` answers.
fn put_item(place: &Place, board: &str, item: Value) -> Answer {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::ItemPut {
            board: Id::new(board).unwrap(),
            item: serde_json::from_value(item).unwrap(),
            transient: false,
        },
    );
    client::call(&place.socket(), &call).unwrap().answer
}

#[test]
fn a_scene_without_a_renderer_is_held_with_its_models_facts_and_the_rest_of_its_board_works() {
    let place = Place::new("scene-plain");
    place.watch(pid(result(&place.run(&["start"]))));
    let cube = put_content(
        &place,
        cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0]}}),
            &[],
        ),
    );
    let document = json!({
        "title": "A scene and a button",
        "items": [
            {"id": "view", "content": {"kind": "scene", "nodes": [{"id": "cube", "model": cube, "move": [2, 0, 0]}]}},
            {"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}}
        ],
        "state": {"presses": 0}
    });
    fs::write(place.dir.join("scene.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "plain",
        "--file",
        place.dir.join("scene.json").to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    // The stand-in draws the board, the scene a plain panel, which it reaches, and presses the button below it. What
    // the panel says, its nodes and models, a unit test of `shown` reads from egui's shapes.
    assert_eq!(
        stand_in(
            &place,
            "plain",
            json!([{"scroll": "view", "by": [0, 10]}, {"click": "go"}])
        ),
        json!({"presses": 1})
    );
    let got = result(&place.run(&["board", "get", "plain", "--session", "s1"])).clone();
    let held = &got["items"][0]["content"];
    assert_eq!(held["kind"], "scene", "{held}");
    assert_eq!(held["nodes"][0]["move"], json!([2.0, 0.0, 0.0]), "{held}");
    assert_eq!(held["models"][&cube]["triangles"], 12, "{held}");
    assert_eq!(
        held["bounds"],
        json!([[1.5, -0.5, -0.5], [2.5, 0.5, 0.5]]),
        "{held}"
    );

    // A model the store lacks, and one that names a file beside it, are refused as the scene is put.
    let refused = |item: Value| match put_item(&place, "plain", item) {
        Answer::Failed(failure) => failure,
        Answer::Done(result) => panic!("done: {result}"),
    };
    let lacking = refused(json!({"id": "view", "content": {"kind": "scene",
        "nodes": [{"model": "0e7d91c4b2f35a6819e2d3c4b5a69788"}]}}));
    assert_eq!(lacking.code, Code::NoSuchContent, "{lacking:?}");
    let beside = put_content(
        &place,
        json!({"asset": {"version": "2.0"}, "buffers": [{"uri": "cube.bin", "byteLength": 4}]})
            .to_string()
            .into_bytes(),
    );
    let failure =
        refused(json!({"id": "view", "content": {"kind": "scene", "nodes": [{"model": beside}]}}));
    assert_eq!(failure.code, Code::BadContent, "{failure:?}");
    assert_eq!(
        failure.message,
        "the model names a file beside it, `cube.bin`, and the canvas reads a model's files from its store, by \
         their store names alone"
    );
    assert!(
        failure
            .hint
            .contains("gltf-transform copy model.gltf model.glb"),
        "{failure:?}"
    );
    // The critic's hostile models (canvas #22) are refused too: an accessor of no element, which made the loader
    // panic; positions of 1e308 scaled by 10, whose bounds read as no number and lost the board at the next start;
    // and a sparse accessor that claims a billion elements in a mesh no node shows, which the loader would make room
    // for.
    let cube_bytes = cube_glb(
        &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0]}}),
        &[],
    );
    let zero = repack(&cube_bytes, |json| json["accessors"][0]["count"] = json!(0));
    let huge = repack(&cube_bytes, |json| {
        json["accessors"][0]["min"] = json!([-1e308, -1e308, -1e308]);
        json["accessors"][0]["max"] = json!([1e308, 1e308, 1e308]);
        json["nodes"][0]["scale"] = json!([10, 10, 10]);
    });
    let claims = repack(&cube_bytes, |json| {
        json["accessors"].as_array_mut().unwrap().push(json!({
            "componentType": 5126, "count": 1_000_000_000_u64, "type": "VEC3",
            "min": [0, 0, 0], "max": [0, 0, 0],
            "sparse": {"count": 1, "indices": {"bufferView": 2, "componentType": 5123},
                       "values": {"bufferView": 0}}}));
        json["meshes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"primitives": [{"attributes": {"POSITION": 3}, "mode": 0}]}));
    });
    for (bytes, code, says) in [
        (zero, Code::BadContent, "`accessors[0]` holds no element"),
        (huge, Code::BadContent, "holds -1e308"),
        (
            claims,
            Code::TooLarge,
            "`accessors[3]` says it holds 1000000000 elements",
        ),
    ] {
        let model = put_content(&place, bytes);
        let failure = refused(
            json!({"id": "view", "content": {"kind": "scene", "nodes": [{"model": model}]}}),
        );
        assert_eq!(failure.code, code, "{failure:?}");
        assert!(failure.message.contains(says), "{failure:?}");
    }
    // The board is as it was.
    assert_eq!(
        result(&place.run(&["board", "get", "plain", "--session", "s1"]))["revision"],
        1
    );
}

#[test]
fn a_scene_shows_a_model_past_one_calls_cap_that_the_command_line_put_in_parts() {
    let place = Place::rendering("scene-parts");
    place.watch(pid(result(&place.run(&["start"]))));
    // A cube whose buffer carries 18 MiB, most of it no view's: past what one call carries (canvas #60).
    let (mut json, mut bin) = cube_parts(
        &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.6, 0.9, 1.0]}}),
        &[],
        None,
    );
    bin.resize(18 * 1024 * 1024, 0);
    json["buffers"][0]["byteLength"] = json!(bin.len());
    let file = place.dir.join("wide.glb");
    let model = glb_of(&json, bin);
    fs::write(&file, &model).unwrap();

    let put = place.run(&[
        "content",
        "put",
        "--kind",
        "model",
        "--file",
        file.to_str().unwrap(),
    ]);
    let kept = result(&put).clone();
    assert_eq!(kept["size"], model.len(), "{kept}");
    let hash = kept["hash"].as_str().unwrap().to_owned();
    let background = format!(
        "#{:02x}{:02x}{:02x}",
        SCENE_GROUND[0], SCENE_GROUND[1], SCENE_GROUND[2]
    );
    let document = json!({
        "title": "A wide model",
        "items": [{"id": "view", "content": {"kind": "scene", "size": [320, 200], "background": background,
            "nodes": [{"id": "cube", "model": hash}]}}]
    });
    fs::write(place.dir.join("wide.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "wide",
        "--file",
        place.dir.join("wide.json").to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let got = result(&place.run(&["board", "get", "wide", "--session", "s1"])).clone();
    let held = &got["items"][0]["content"];
    assert_eq!(held["models"][&hash]["triangles"], 12, "{held}");
    assert_eq!(
        held["bounds"],
        json!([[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]),
        "{held}"
    );
    // The view loads the model from the store, all 18 MiB of it, and shows the blue cube.
    let shot_file = place.dir.join("wide.png");
    let alone = place.run(&[
        "snapshot",
        "wide",
        "--item",
        "view",
        "--out",
        shot_file.to_str().unwrap(),
        "--size",
        "400x260",
        "--session",
        "s1",
    ]);
    assert!(alone.is_ok(), "{:?}", alone.answer());
    let shot = picture(&shot_file, 400, 260);
    let [x, y, width, height] = box_of(&shot, SCENE_GROUND).expect("the scene's background shows");
    let panel = image::imageops::crop_imm(&shot, x, y, width, height).to_image();
    let blue = panel
        .pixels()
        .filter(|pixel| !near(pixel.0, SCENE_GROUND) && bluish(pixel.0))
        .count();
    assert!(
        blue > 4_000,
        "{blue} of the panel's pixels are the cube's blue"
    );
    // The same file put again is answered with the same name: the store holds it whole.
    assert_eq!(
        result(&place.run(&[
            "content",
            "put",
            "--kind",
            "model",
            "--file",
            file.to_str().unwrap(),
        ]))["hash"],
        hash.as_str()
    );
}

/// The GLB `file` with its JSON chunk changed by `change`, its binary chunk as it was.
fn repack(file: &[u8], change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let json_length =
        usize::try_from(u32::from_le_bytes(file[12..16].try_into().unwrap())).unwrap();
    let mut json: Value = serde_json::from_slice(&file[20..20 + json_length]).unwrap();
    let rest = &file[20 + json_length..];
    change(&mut json);
    let mut text = json.to_string().into_bytes();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let length = u32::try_from(12 + 8 + text.len() + rest.len()).unwrap();
    let mut out = b"glTF".to_vec();
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(rest);
    out
}

#[test]
fn a_model_whose_nodes_nest_as_deep_as_a_model_may_renders_and_the_canvas_lives_on() {
    // The loader spawns a model's nodes, and Bevy propagates their transforms, one call deeper per level: a chain as
    // deep as `MAX_MODEL_DEPTH` must render on their threads' stacks.
    let place = Place::rendering("scene-deep");
    place.watch(pid(result(&place.run(&["start"]))));
    let deep = repack(
        &cube_glb(
            &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0]}}),
            &[],
        ),
        |json| {
            let depth = symbios_canvas_protocol::scene::MAX_MODEL_DEPTH;
            let nodes: Vec<Value> = (0..depth)
                .map(|index| {
                    if index + 1 == depth {
                        json!({"mesh": 0})
                    } else {
                        json!({"children": [index + 1], "translation": [0.0, 0.0, 0.0]})
                    }
                })
                .collect();
            json["nodes"] = json!(nodes);
        },
    );
    let model = put_content(&place, deep);
    let background = format!(
        "#{:02x}{:02x}{:02x}",
        SCENE_GROUND[0], SCENE_GROUND[1], SCENE_GROUND[2]
    );
    let document = json!({"title": "Deep", "items": [
        {"id": "view", "content": {"kind": "scene", "size": [320, 200], "background": background,
            "nodes": [{"model": model}]}}]});
    let file = |name: &str| place.dir.join(name);
    fs::write(file("deep.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "deep",
        "--file",
        file("deep.json").to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let got = result(&place.run(&["board", "get", "deep", "--session", "s1"])).clone();
    let entities = &got["items"][0]["content"]["models"][&model]["entities"];
    assert_eq!(
        entities,
        &json!(symbios_canvas_protocol::scene::MAX_MODEL_DEPTH + 1)
    );
    let alone = place.run(&[
        "snapshot",
        "deep",
        "--item",
        "view",
        "--out",
        file("deep.png").to_str().unwrap(),
        "--size",
        "400x260",
        "--session",
        "s1",
    ]);
    assert!(alone.is_ok(), "{:?}", alone.answer());
    let shot = picture(&file("deep.png"), 400, 260);
    let [x, y, width, height] = box_of(&shot, SCENE_GROUND).expect("the scene's background shows");
    let panel = image::imageops::crop_imm(&shot, x, y, width, height).to_image();
    let drawn = panel
        .pixels()
        .filter(|pixel| !near(pixel.0, SCENE_GROUND))
        .count();
    assert!(
        drawn > 4_000,
        "{drawn} of the panel's pixels are the cube's"
    );
    assert!(place.run(&["status"]).is_ok(), "the canvas lives on");
}

#[test]
fn a_scenes_camera_follows_the_values_it_names_which_the_stand_in_turns_and_a_document_naming_none_is_refused()
 {
    let place = Place::new("scene-camera");
    place.watch(pid(result(&place.run(&["start"]))));
    let scene = |camera: Value| {
        json!({"kind": "scene", "size": [320, 200], "nodes": [{"box": [1, 1, 1]}],
                                      "camera": camera})
    };
    let apply = |document: Value| {
        let file = place.dir.join("views.json");
        fs::write(&file, document.to_string()).unwrap();
        place.run(&[
            "board",
            "apply",
            "views",
            "--file",
            file.to_str().unwrap(),
            "--session",
            "s1",
        ])
    };

    // The command line finds a name the state does not declare, and one of another type, at their places.
    let refused = apply(json!({
        "title": "Views",
        "state": {"yaw": 0, "mood": "calm"},
        "items": [{"id": "a", "content": scene(json!({"yaw": "turn", "target": [0, "mood", 0]}))}]
    }));
    match refused.answer() {
        Answer::Failed(failure) => {
            let told: Vec<(&str, Code)> = failure
                .problems
                .iter()
                .map(|problem| (problem.at.as_str(), problem.code))
                .collect();
            assert_eq!(
                told,
                [
                    ("items[0].content.camera.yaw", Code::NoSuchState),
                    ("items[0].content.camera.target[1]", Code::BadDocument)
                ],
                "{failure:?}"
            );
        }
        Answer::Done(result) => panic!("done: {result}"),
    }

    // Two views naming the same values: the stand-in's drag on one sets them, as the person's would, with no event.
    let applied = apply(json!({
        "title": "Views",
        "state": {"yaw": 0, "pitch": 10},
        "layout": {"row": [{"item": "a"}, {"item": "b"}]},
        "items": [
            {"id": "a", "content": scene(json!({"yaw": "yaw", "pitch": "pitch", "distance": 4}))},
            {"id": "b", "content": scene(json!({"yaw": "yaw", "pitch": "pitch"}))}
        ]
    }));
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let turned = stand_in(
        &place,
        "views",
        json!([{"drag": "b", "from": [0.5, 0.5], "to": [0.3, 0.5]}]),
    );
    let yaw = turned["yaw"].as_f64().unwrap();
    assert!(yaw > 0.0 && turned["pitch"] == 10, "{turned}");
    let got = result(&place.run(&["state", "get", "views", "--session", "s1"])).clone();
    assert_eq!(got["state"]["yaw"], turned["yaw"], "{got}");
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    assert_eq!(events, json!([]), "a turn of the camera is no event");
    // A scene without a `do` takes no click.
    let clicked = stand_in_fails(&place, "views", json!([{"click": "a"}]));
    assert_eq!(clicked.code, Code::BadRequest, "{clicked:?}");
}

#[test]
fn a_scenes_snapshot_draws_its_camera_from_the_values_given_in_each_moment_without_moving_the_board()
 {
    let place = Place::rendering("scene-turned");
    place.watch(pid(result(&place.run(&["start"]))));
    let background = format!(
        "#{:02x}{:02x}{:02x}",
        SCENE_GROUND[0], SCENE_GROUND[1], SCENE_GROUND[2]
    );
    const RED: [u8; 3] = [0xc0, 0x30, 0x30];
    const BLUE: [u8; 3] = [0x30, 0x50, 0xc0];
    // A red box to +x and a blue one to -x, seen level from yaw 0, from +z: the red one on the right.
    let document = json!({
        "title": "Turned",
        "state": {"yaw": 0},
        "items": [{"id": "view", "content": {"kind": "scene", "size": [320, 200], "background": background,
            "ground": false, "tonemapping": false,
            "camera": {"yaw": "yaw", "pitch": 0, "distance": 6, "target": [0, 0, 0]},
            "nodes": [
                {"box": [1, 1, 1], "move": [1.2, 0, 0], "color": "#c03030", "unlit": true},
                {"box": [1, 1, 1], "move": [-1.2, 0, 0], "color": "#3050c0", "unlit": true}
            ]}}]
    });
    let file = place.dir.join("turned.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "turned",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let red_right_of_blue = |picture: &image::RgbImage| {
        let (red, _, _) = centre_of_colour(picture, RED).expect("the red box shows");
        let (blue, _, _) = centre_of_colour(picture, BLUE).expect("the blue box shows");
        red > blue
    };

    let (front, _) = scene_alone(&place, "turned", "view", 320, 200);
    assert!(red_right_of_blue(&front));
    // `--state yaw=180` draws it from behind, the red box on the left, and the board's yaw stays.
    let path = place.dir.join("behind.png");
    let behind = place.run(&[
        "snapshot",
        "turned",
        "--item",
        "view",
        "--out",
        path.to_str().unwrap(),
        "--size",
        "360x240",
        "--state",
        "yaw=180",
        "--session",
        "s1",
    ]);
    assert!(behind.is_ok(), "{:?}", behind.answer());
    assert!(!red_right_of_blue(&picture(&path, 360, 240)));
    let state = result(&place.run(&["state", "get", "turned", "--session", "s1"])).clone();
    assert_eq!(state["state"]["yaw"], 0, "{state}");

    // Moments of their own values: each frame of the strip from its own yaw.
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        serde_json::from_value(
            json!({"command": "snapshot", "board": "turned", "item": "view",
            "size": {"width": 360, "height": 240},
            "moments": [{"state": {"yaw": 180}}, {"state": {"yaw": 0}}]}),
        )
        .unwrap(),
    );
    let strip = match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result,
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    };
    let png: symbios_canvas_protocol::Bytes = serde_json::from_value(strip["png"].clone()).unwrap();
    let whole = image::load_from_memory(&png.0).unwrap().to_rgb8();
    let frames = strip["frames"].as_array().expect("a strip's frames");
    let frame = |index: usize| {
        let at = |key: &str| u32::try_from(frames[index][key].as_u64().unwrap()).unwrap();
        image::imageops::crop_imm(&whole, at("x"), at("y"), at("width"), at("height")).to_image()
    };
    assert!(
        !red_right_of_blue(&frame(0)),
        "the first moment, from behind"
    );
    assert!(red_right_of_blue(&frame(1)), "the second, from the front");
    let state = result(&place.run(&["state", "get", "turned", "--session", "s1"])).clone();
    assert_eq!(state["state"]["yaw"], 0, "{state}");
}

#[test]
fn a_model_put_from_the_command_line_shows_in_a_scene_and_canvas_show_shows_one_alone_as_a_plain_panel()
 {
    let place = Place::new("model-cli");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    let cube = cube_glb(
        &json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.3, 0.1, 1.0]}}),
        &[],
    );
    fs::write(file("cube.glb"), &cube).unwrap();
    // `canvas content put` keeps a model, checked as the canvas checks one, and answers its hash.
    let kept = place.run(&[
        "content",
        "put",
        "--kind",
        "model",
        "--file",
        &path("cube.glb"),
    ]);
    let hash = result(&kept)["hash"].as_str().unwrap().to_owned();
    assert_eq!(
        hash,
        symbios_canvas_protocol::ContentHash::of(&cube).to_string()
    );
    // A scene names it by that hash, and another node by its file, which the command line puts first: one model.
    fs::write(
        file("scene.json"),
        json!({"nodes": [{"id": "one", "model": hash},
                         {"id": "two", "file": path("cube.glb"), "move": [2, 0, 0]}]})
        .to_string(),
    )
    .unwrap();
    result(&place.run(&[
        "board",
        "new",
        "room",
        "--title",
        "A room",
        "--session",
        "s1",
    ]));
    let put = place.run(&[
        "item",
        "put",
        "room",
        "view",
        "--kind",
        "scene",
        "--file",
        &path("scene.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&put)["revision"], 2, "{:?}", put.answer());
    let got = result(&place.run(&["board", "get", "room", "--session", "s1"])).clone();
    let held = &got["items"][0]["content"];
    assert_eq!(held["nodes"][1]["model"], json!(hash), "{held}");
    assert_eq!(held["models"][&hash]["triangles"], 12, "{held}");
    assert_eq!(held["models"][&hash]["pixels"], 0, "{held}");
    assert_eq!(
        held["bounds"],
        json!([[-0.5, -0.5, -0.5], [2.5, 0.5, 0.5]]),
        "{held}"
    );

    // `canvas show` shows a model alone, in a scene of one node whose camera frames it.
    let shown = place.run(&["show", &path("cube.glb"), "--session", "s1"]);
    assert_eq!(
        result(&shown)["files"],
        json!([{"file": path("cube.glb"), "item": "cube", "kind": "scene"}])
    );
    let got = result(&place.run(&["board", "get", "show", "--session", "s1"])).clone();
    let held = &got["items"][0]["content"];
    assert_eq!(held["kind"], "scene", "{held}");
    assert_eq!(held["nodes"], json!([{"model": hash}]), "{held}");
    assert_eq!(
        held.get("camera"),
        None,
        "the camera frames the model: {held}"
    );
    assert_eq!(held["bounds"], json!([[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]));
    // Without a renderer the scene is a plain panel, which the stand-in reaches: what it says, a unit test of `shown`
    // reads from egui's shapes.
    assert!(stand_in(&place, "show", json!([{"scroll": "cube", "by": [0, 10]}])).is_object());

    // A model the canvas would refuse is refused by the command line before it is sent: the store never holds it.
    let draco = repack(&cube, |json| {
        json["extensionsUsed"] = json!(["KHR_draco_mesh_compression"]);
        json["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    });
    fs::write(file("draco.glb"), &draco).unwrap();
    let refused = place.run(&[
        "content",
        "put",
        "--kind",
        "model",
        "--file",
        &path("draco.glb"),
    ]);
    assert_eq!(code(&refused), Code::BadContent);
    let draco_hash = symbios_canvas_protocol::ContentHash::of(&draco).to_string();
    assert_eq!(
        result(&place.run(&["content", "has", &draco_hash]))["lacking"],
        json!([draco_hash])
    );
    // A model whose image is a WebP, shown, is a problem of its item, and the board stays as it was.
    let webp = cube_glb_of(
        &json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}),
        &[],
        Some((b"RIFF\x10\0\0\0WEBPVP8 rest", "image/webp")),
    );
    fs::write(file("webp.glb"), &webp).unwrap();
    let refused = place.run(&["show", &path("webp.glb"), "--session", "s1"]);
    let Answer::Failed(failure) = refused.answer() else {
        panic!("shown: {:?}", refused.answer());
    };
    assert_eq!(failure.code, Code::BadDocument, "{failure:?}");
    assert_eq!(failure.problems[0].at, "items[0]", "{failure:?}");
    assert!(
        failure.problems[0]
            .message
            .contains("the model's `images[0]` is a WebP"),
        "{failure:?}"
    );
    assert_eq!(
        result(&place.run(&["board", "get", "show", "--session", "s1"]))["revision"],
        1
    );
}

/// The JPEG of `image`, at quality 90.
fn jpeg_of(image: &image::RgbImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(image)
        .unwrap();
    bytes
}

/// How many pixels of `picture` are mostly the channel `channel`, each other channel at least 60 steps under it.
fn mostly(picture: &image::RgbImage, channel: usize) -> usize {
    picture
        .pixels()
        .filter(|pixel| {
            (0..3).all(|other| {
                other == channel || pixel.0[channel] >= pixel.0[other].saturating_add(60)
            })
        })
        .count()
}

#[test]
fn canvas_show_of_a_model_renders_it_framed_with_its_png_or_jpeg_texture_showing() {
    let place = Place::rendering("model-show");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    // A texture of two halves, each face of the cube the whole texture, unlit, so that its colours show as they are.
    let halves = |left: [u8; 3], right: [u8; 3]| {
        image::RgbImage::from_fn(64, 64, |x, _| image::Rgb(if x < 32 { left } else { right }))
    };
    let (red, green, blue) = ([200, 40, 40], [40, 200, 40], [40, 40, 200]);
    let unlit = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
                       "extensions": {"KHR_materials_unlit": {}}});
    let painted = cube_glb_of(
        &unlit,
        &["KHR_materials_unlit"],
        Some((&png_of(&halves(red, blue)), "image/png")),
    );
    let photo = cube_glb_of(
        &unlit,
        &["KHR_materials_unlit"],
        Some((&jpeg_of(&halves(green, blue)), "image/jpeg")),
    );
    fs::write(file("painted.glb"), &painted).unwrap();
    fs::write(file("photo.glb"), &photo).unwrap();
    let shown = place.run(&[
        "show",
        &path("painted.glb"),
        &path("photo.glb"),
        "--session",
        "s1",
    ]);
    assert!(shown.is_ok(), "{:?}", shown.answer());
    let got = result(&place.run(&["board", "get", "show", "--session", "s1"])).clone();
    let painted_hash = symbios_canvas_protocol::ContentHash::of(&painted).to_string();
    assert_eq!(
        got["items"][0]["content"]["models"][&painted_hash]["pixels"],
        64 * 64
    );
    for (item, colours) in [("painted", [0, 2]), ("photo", [1, 2])] {
        let out = path(&format!("{item}.png"));
        let taken = place.run(&[
            "snapshot",
            "show",
            "--item",
            item,
            "--out",
            &out,
            "--size",
            "700x480",
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{item}: {:?}", taken.answer());
        let shot = picture(Path::new(&out), 700, 480);
        // The model shows, and its texture on it: both halves' colours, each over a good share of its faces.
        for channel in colours {
            let count = mostly(&shot, channel);
            eprintln!("{item}: {count} pixels mostly of channel {channel}");
            assert!(
                count > 2_000,
                "{item}: {count} pixels mostly of channel {channel}"
            );
        }
        let other = 3 - colours[0] - colours[1];
        assert!(
            mostly(&shot, other) < 50,
            "{item}: no colour of the other texture"
        );
    }
}

#[test]
fn canvas_show_of_a_gltf_with_its_bin_and_png_beside_it_puts_each_file_and_renders_its_texture() {
    let place = Place::rendering("gltf-beside");
    place.watch(pid(result(&place.run(&["start"]))));
    // A cube's glTF, its buffer in `cube.bin` beside it and its texture of two halves, red and blue, in a subfolder,
    // the space in its name percent-encoded as glTF's URIs are; unlit, so that its colours show as they are.
    let folder = place.dir.join("model");
    fs::create_dir_all(folder.join("textures")).unwrap();
    let halves = image::RgbImage::from_fn(64, 64, |x, _| {
        image::Rgb(if x < 32 { [200, 40, 40] } else { [40, 40, 200] })
    });
    let png = png_of(&halves);
    let unlit = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
                       "extensions": {"KHR_materials_unlit": {}}});
    let (mut json, bin) = cube_parts(
        &unlit,
        &["KHR_materials_unlit"],
        Some(Texture::Named("textures/red%20blue.png")),
    );
    json["buffers"][0]["uri"] = json!("cube.bin");
    fs::write(folder.join("cube.bin"), &bin).unwrap();
    fs::write(folder.join("textures").join("red blue.png"), &png).unwrap();
    let gltf = folder.join("cube.gltf");
    fs::write(&gltf, json.to_string()).unwrap();
    let shown = place.run(&["show", gltf.to_str().unwrap(), "--session", "s1"]);
    assert!(shown.is_ok(), "{:?}", shown.answer());
    // The store holds the model, its buffer and its image, each by its hash, and the model's facts count them.
    let (bin_hash, png_hash) = (
        symbios_canvas_protocol::ContentHash::of(&bin).to_string(),
        symbios_canvas_protocol::ContentHash::of(&png).to_string(),
    );
    let lacking = place.run(&["content", "has", &bin_hash, &png_hash]);
    assert_eq!(result(&lacking)["lacking"], json!([]));
    let got = result(&place.run(&["board", "get", "show", "--session", "s1"])).clone();
    let models = got["items"][0]["content"]["models"].as_object().unwrap();
    let facts = models.values().next().unwrap();
    assert_eq!(
        (facts["format"].as_str(), facts["pixels"].as_u64()),
        (Some("gltf"), Some(64 * 64))
    );
    assert!(
        facts["decoded"].as_u64().unwrap() > (bin.len() + png.len()) as u64,
        "{facts}"
    );
    let out = place.dir.join("cube.png");
    let taken = place.run(&[
        "snapshot",
        "show",
        "--item",
        "cube",
        "--out",
        out.to_str().unwrap(),
        "--size",
        "700x480",
        "--session",
        "s1",
    ]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    let shot = picture(&out, 700, 480);
    // The model shows with its texture from its file: both halves' colours, each over a good share of its faces.
    for channel in [0, 2] {
        let count = mostly(&shot, channel);
        eprintln!("gltf beside: {count} pixels mostly of channel {channel}");
        assert!(count > 2_000, "{count} pixels mostly of channel {channel}");
    }
    assert!(mostly(&shot, 1) < 50, "no green");

    // `canvas content put` of a glTF with a file beside it puts the file too, here another buffer.
    let mut longer = bin.clone();
    longer.extend_from_slice(&[0; 4]);
    fs::write(folder.join("longer.bin"), &longer).unwrap();
    json["buffers"][0]["uri"] = json!("longer.bin");
    let other = folder.join("other.gltf");
    fs::write(&other, json.to_string()).unwrap();
    let put = place.run(&[
        "content",
        "put",
        "--kind",
        "model",
        "--file",
        other.to_str().unwrap(),
    ]);
    assert!(put.is_ok(), "{:?}", put.answer());
    let longer_hash = symbios_canvas_protocol::ContentHash::of(&longer).to_string();
    let lacking = place.run(&[
        "content",
        "has",
        &longer_hash,
        result(&put)["hash"].as_str().unwrap(),
    ]);
    assert_eq!(result(&lacking)["lacking"], json!([]));
    // A model that names a file of the store by its store name, which the store lacks, is refused as it is shown.
    let absent = symbios_canvas_protocol::ContentHash::of(b"never put");
    json["buffers"][0]["uri"] = json!(format!("{absent}.bin"));
    let model = put_content(&place, json.to_string().into_bytes());
    let failure = match put_item(
        &place,
        "show",
        json!({"id": "absent", "content": {"kind": "scene", "nodes": [{"model": model}]}}),
    ) {
        Answer::Failed(failure) => failure,
        Answer::Done(result) => panic!("done: {result}"),
    };
    assert_eq!(failure.code, Code::BadContent, "{failure:?}");
    assert_eq!(
        failure.message,
        format!(
            "the model's `buffers[0]` names `{absent}.bin`, a file the canvas's store does not hold"
        )
    );
    assert!(
        failure.hint.starts_with("put the file first"),
        "{failure:?}"
    );
}

#[test]
fn a_gltf_whose_png_beside_it_does_not_decode_shows_its_view_failed_and_a_snapshot_of_it_answers_at_once()
 {
    let place = Place::rendering("gltf-bad-png");
    place.watch(pid(result(&place.run(&["start"]))));
    // The cube of the test above, its texture a PNG whose signature and header are whole and whose rest is spoiled:
    // the put checks an image file by its header alone, so the canvas keeps the model, and its image fails as it loads.
    let folder = place.dir.join("model");
    fs::create_dir_all(&folder).unwrap();
    let halves = image::RgbImage::from_fn(64, 64, |x, _| {
        image::Rgb(if x < 32 { [200, 40, 40] } else { [40, 40, 200] })
    });
    let mut png = png_of(&halves);
    for byte in png.iter_mut().skip(40) {
        *byte = 0x55;
    }
    let unlit = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
                       "extensions": {"KHR_materials_unlit": {}}});
    let (mut json, bin) = cube_parts(
        &unlit,
        &["KHR_materials_unlit"],
        Some(Texture::Named("bad.png")),
    );
    json["buffers"][0]["uri"] = json!("cube.bin");
    fs::write(folder.join("cube.bin"), &bin).unwrap();
    fs::write(folder.join("bad.png"), &png).unwrap();
    let gltf = folder.join("cube.gltf");
    fs::write(&gltf, json.to_string()).unwrap();
    let shown = place.run(&["show", gltf.to_str().unwrap(), "--session", "s1"]);
    assert!(shown.is_ok(), "{:?}", shown.answer());
    // Its view ends failed, as one whose model fails to load does, rather than loading for good: a snapshot, which
    // waits for every view it shows to be ready or failed, answers well within the 20 s it is given.
    let out = place.dir.join("cube.png");
    let started = Instant::now();
    let taken = place.run(&[
        "snapshot",
        "show",
        "--item",
        "cube",
        "--out",
        out.to_str().unwrap(),
        "--size",
        "700x480",
        "--session",
        "s1",
    ]);
    let took = started.elapsed();
    assert!(taken.is_ok(), "after {took:?}: {:?}", taken.answer());
    assert!(took < Duration::from_secs(15), "{took:?}");
    // What it shows is why, in the theme's colour of errors, a pure red, and no face of the model: none of its blue.
    // The words are on the view's patch, from its top left, where the model would show, not under the patch.
    let shot = picture(&out, 700, 480);
    let rows: Vec<u32> = shot
        .enumerate_pixels()
        .filter(|(_, _, pixel)| pixel.0[0] >= 230 && pixel.0[1] <= 40 && pixel.0[2] <= 40)
        .map(|(_, row, _)| row)
        .collect();
    let said = rows.len();
    let lowest = rows.iter().copied().max().unwrap_or_default();
    let blue = mostly(&shot, 2);
    eprintln!(
        "bad png: after {took:?}, {said} pixels of the error's red, down to row {lowest}, {blue} mostly blue"
    );
    assert!(said > 500, "{said} pixels of the error's red");
    assert!(
        lowest < 240,
        "the words at the top of the view's patch, not under it: red down to row {lowest} of 480"
    );
    assert!(
        blue < 1_000,
        "{blue} pixels mostly blue, as a face of the model shows thousands"
    );
    // The view says in the canvas's words which of the model's files failed; the log has those words with the board
    // and the item, and Bevy's whole error after them. The log is written off the frame: its line is let come.
    let words =
        "item cube: one of the model's images, a PNG, does not decode: Failed to load asset";
    let lines = || -> Vec<String> {
        fs::read_to_string(place.state().join("canvas.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(words))
            .map(str::to_owned)
            .collect()
    };
    let waited = Instant::now();
    while lines().is_empty() && waited.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    let logged = lines();
    eprintln!("bad png: logged {logged:?}");
    assert!(
        !logged.is_empty() && logged.iter().all(|line| line.contains("board s1/show")),
        "{logged:?}"
    );
}

#[test]
fn a_model_with_an_animation_and_a_morph_target_spawns_and_renders_in_its_scene() {
    let place = Place::rendering("animated");
    place.watch(pid(result(&place.run(&["start"]))));
    let unlit = json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.1, 0.1, 1.0]},
                       "extensions": {"KHR_materials_unlit": {}}});
    let (mut json, mut bin) = cube_parts(&unlit, &["KHR_materials_unlit"], None);
    // Times 0 and 1, translations of node 0 there and back again; a morph target of the cube's positions, its weight
    // 0. With animations the loader spawns an animation player and the targets of its channels, through reflection,
    // whose failure would end the app.
    let start = bin.len();
    for time in [0.0_f32, 1.0] {
        bin.extend_from_slice(&time.to_le_bytes());
    }
    for value in [0.0_f32, 0.0, 0.0, 0.0, 0.2, 0.0] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    let views = json["bufferViews"].as_array_mut().unwrap();
    views.push(json!({"buffer": 0, "byteOffset": start, "byteLength": 8}));
    views.push(json!({"buffer": 0, "byteOffset": start + 8, "byteLength": 24}));
    let accessors = json["accessors"].as_array_mut().unwrap();
    accessors.push(
        json!({"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR",
                          "min": [0], "max": [1]}),
    );
    accessors.push(json!({"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC3"}));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    json["nodes"][0]["name"] = json!("cube");
    json["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
    json["meshes"][0]["weights"] = json!([0.0]);
    json["animations"] = json!([{
        "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}},
                     {"sampler": 1, "target": {"node": 0, "path": "weights"}}],
        "samplers": [{"input": 3, "output": 4}, {"input": 3, "output": 3}]
    }]);
    let model = put_content(&place, glb_of(&json, bin));
    let document = json!({"title": "anim", "items": [{"id": "cube", "content": {"kind": "scene",
        "nodes": [{"model": model}], "background": "#203040", "ground": false}}]});
    let file = place.dir.join("anim.json");
    fs::write(&file, document.to_string()).unwrap();
    let put = place.run(&[
        "board",
        "apply",
        "anim",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(put.is_ok(), "{:?}", put.answer());
    let out = place.dir.join("anim.png");
    let taken = place.run(&[
        "snapshot",
        "anim",
        "--item",
        "cube",
        "--out",
        out.to_str().unwrap(),
        "--size",
        "400x300",
        "--session",
        "s1",
    ]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    let shot = picture(&out, 400, 300);
    let red = mostly(&shot, 0);
    eprintln!("animated: {red} pixels mostly red");
    assert!(red > 2_000, "{red}");
}

/// The frames of the strip of moments `moments` of the item `item` of session `s1`'s board `board`, each `width` by
/// `height`, taken through the protocol (#51).
fn strip_frames(
    place: &Place,
    (board, item): (&str, &str),
    (width, height): (u32, u32),
    moments: Value,
) -> Vec<image::RgbImage> {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        serde_json::from_value(json!({"command": "snapshot", "board": board, "item": item,
            "size": {"width": width, "height": height}, "moments": moments}))
        .unwrap(),
    );
    let strip = match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result,
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    };
    let png: symbios_canvas_protocol::Bytes = serde_json::from_value(strip["png"].clone()).unwrap();
    let whole = image::load_from_memory(&png.0).unwrap().to_rgb8();
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        whole.save(dir.join(format!("{board}-strip.png"))).unwrap();
    }
    strip["frames"]
        .as_array()
        .expect("a strip's frames")
        .iter()
        .map(|frame| {
            let at = |key: &str| u32::try_from(frame[key].as_u64().unwrap()).unwrap();
            image::imageops::crop_imm(&whole, at("x"), at("y"), at("width"), at("height"))
                .to_image()
        })
        .collect()
}

/// The issue's "done when" (canvas #56): a camera flies a path round a model in time with a clock, on tracks of its
/// yaw and its pitch, and a strip snapshot of five moments shows five places on it, the board's clock standing where
/// it stood. A click of the stand-in on the model runs its node's `do`, which the item lacks, with the point it hit.
#[test]
fn a_camera_flies_round_a_model_on_a_clock_and_a_strip_of_five_moments_shows_five_places_on_its_path()
 {
    let place = Place::rendering("scene-flight");
    place.watch(pid(result(&place.run(&["start"]))));
    let unlit = json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.1, 0.1, 1.0]},
                       "extensions": {"KHR_materials_unlit": {}}});
    let (json, bin) = cube_parts(&unlit, &["KHR_materials_unlit"], None);
    let model = put_content(&place, glb_of(&json, bin));
    const BLUE: [u8; 3] = [0x30, 0x50, 0xc0];
    // The model at the middle, a blue box to +x and a green one to -z: from each place round them they stand
    // otherwise.
    let document = json!({
        "title": "Flight",
        "clocks": {"c": {"tempo": 60}},
        "tracks": [
            {"clock": "c", "item": "view", "property": "yaw", "keys": [[0, 0], [20, 360]]},
            {"clock": "c", "item": "view", "property": "pitch", "keys": [[0, 5], [8, 35], [16, 5]], "ease": "in_out"}
        ],
        "items": [{"id": "view", "content": {"kind": "scene", "size": [320, 200], "background": "#203040",
            "ground": false, "tonemapping": false, "camera": {"distance": 7, "target": [0, 0, 0]},
            "nodes": [
                {"model": model, "id": "model", "do": [{"send": "model"}]},
                {"box": [0.6, 0.6, 0.6], "move": [2, 0, 0], "color": "#3050c0", "unlit": true},
                {"box": [0.6, 0.6, 0.6], "move": [0, 0, -2], "color": "#30c050", "unlit": true}
            ]}}]
    });
    let file = place.dir.join("flight.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "flight",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    let frames = strip_frames(
        &place,
        ("flight", "view"),
        (320, 200),
        json!([{"clocks": {"c": 0}}, {"clocks": {"c": 4}}, {"clocks": {"c": 8}}, {"clocks": {"c": 12}},
               {"clocks": {"c": 16}}]),
    );
    assert_eq!(frames.len(), 5);
    for one in 0..5 {
        for other in one + 1..5 {
            let apart = differ(&frames[one], &frames[other]);
            eprintln!("frames {one} and {other}: {apart} pixels apart");
            assert!(
                apart > 1_000,
                "frames {one} and {other} differ in {apart} pixels"
            );
        }
    }
    // At beat 0, yaw 0, from +z: the blue box to +x stands right of the middle; at beat 8, yaw 144, left of it.
    let (blue_x, _, _) = centre_of_colour(&frames[0], BLUE).expect("the blue box shows");
    assert!(blue_x > frames[0].width() / 2, "{blue_x}");
    let (blue_x, _, _) = centre_of_colour(&frames[2], BLUE).expect("the blue box shows");
    assert!(blue_x < frames[2].width() / 2, "{blue_x}");
    let clock =
        result(&place.run(&["state", "get", "flight", "--session", "s1"]))["clocks"]["c"].clone();
    assert_eq!(
        clock["position"], 0,
        "the board's clock stands where it stood: {clock}"
    );

    // The stand-in's click on the model, at beat 0 straight ahead, runs the model node's `do`.
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let call = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::StandIn {
                board: Id::new("flight").unwrap(),
                input: serde_json::from_value(json!([{"click": "view"}])).unwrap(),
                size: None,
            },
        );
        match client::call(&place.socket(), &call).unwrap().answer {
            Answer::Done(_) => break,
            Answer::Failed(failure) => {
                assert!(
                    failure.message.contains("not ready to pick yet"),
                    "{failure:?}"
                );
                assert!(Instant::now() < until, "the stand-in's stage is built");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let sends: Vec<&Value> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .collect();
    assert_eq!(sends.len(), 1, "one click, one send: {events}");
    let send = &sends[0]["payload"];
    assert_eq!(
        (&send["what"], &send["item"], &send["node"]),
        (&json!("model"), &json!("view"), &json!("model")),
        "{send}"
    );
    assert!(send["point"].is_array(), "{send}");
}

/// A model's own animation plays by its name on a board's clock (canvas #56): a moment's snapshot poses it at the
/// clock's beat, a beat a second at tempo 60, round its length; and a name the model lacks is refused.
#[test]
fn an_animated_models_snapshot_poses_it_at_its_clocks_beat_in_each_moment_and_a_name_it_lacks_is_refused()
 {
    let place = Place::rendering("scene-animation");
    place.watch(pid(result(&place.run(&["start"]))));
    let model = put_sliding_cube(&place);
    let refused = apply_slide(&place, &model, "Walk");
    assert!(!refused.is_ok());
    let said = format!("{:?}", refused.answer());
    assert!(
        said.contains("has no animation of that name: it names Slide"),
        "{said}"
    );
    let applied = apply_slide(&place, &model, "Slide");
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let models = result(&place.run(&["board", "get", "slide", "--session", "s1"]))["items"][0]["content"]
        ["models"]
        .clone();
    assert!(
        models
            .to_string()
            .contains(r#""animation_names":["Slide"]"#),
        "{models}"
    );

    let frames = strip_frames(
        &place,
        ("slide", "cube"),
        (320, 200),
        json!([{"clocks": {"c": 0}}, {"clocks": {"c": 0.5}}, {"clocks": {"c": 0.9}}, {"clocks": {"c": 2.5}}]),
    );
    let at: Vec<f64> = frames.iter().map(red_middle).collect();
    eprintln!("the cube's middle in each frame: {at:?}");
    assert!(
        at[0] + 20.0 < at[1] && at[1] + 20.0 < at[2],
        "it slides to +x as the beats go: {at:?}"
    );
    assert!(
        (at[3] - at[1]).abs() < 3.0,
        "round its length of a second: {at:?}"
    );
}

/// A strip whose first moment is past an animation's length poses it round the length from that first moment on, as
/// its clip comes with the model's one load (canvas #56's critic): the model's file is read once, for its scene and
/// its animation alike.
#[test]
fn a_strips_first_moment_past_an_animations_length_poses_it_round_the_length_from_one_read_of_its_file()
 {
    let place = Place::rendering("scene-animation-first");
    place.watch(pid(result(&place.run(&["start"]))));
    let model = put_sliding_cube(&place);
    let applied = apply_slide(&place, &model, "Slide");
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let frames = strip_frames(
        &place,
        ("slide", "cube"),
        (320, 200),
        json!([{"clocks": {"c": 2.5}}, {"clocks": {"c": 0.5}}, {"clocks": {"c": 3.9}}, {"clocks": {"c": 0.9}}]),
    );
    let at: Vec<f64> = frames.iter().map(red_middle).collect();
    eprintln!("the cube's middle in each frame: {at:?}");
    assert!(
        (at[0] - at[1]).abs() < 3.0 && (at[2] - at[3]).abs() < 3.0,
        "2.5 as 0.5 and 3.9 as 0.9: {at:?}"
    );
    // The log is written off the frame: the reads are long done, and their lines are let come.
    let read = format!("{model}.glb");
    let reads = || {
        fs::read_to_string(place.state().join("canvas.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("the store serves") && line.contains(&read))
            .count()
    };
    let waited = Instant::now();
    while reads() == 0 && waited.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(200));
    assert_eq!(reads(), 1, "the model's file is read once");
}

/// Puts a red unlit cube whose animation `Slide` carries it from x 0 to x 2 in a second, its node named `cube`, into
/// the store of the canvas of `place`: its hash.
fn put_sliding_cube(place: &Place) -> String {
    let unlit = json!({"pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.1, 0.1, 1.0]},
                       "extensions": {"KHR_materials_unlit": {}}});
    let (mut json, mut bin) = cube_parts(&unlit, &["KHR_materials_unlit"], None);
    // Times 0 and 1, the cube's node at x 0 and then at x 2.
    let start = bin.len();
    for time in [0.0_f32, 1.0] {
        bin.extend_from_slice(&time.to_le_bytes());
    }
    for value in [0.0_f32, 0.0, 0.0, 2.0, 0.0, 0.0] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    let views = json["bufferViews"].as_array_mut().unwrap();
    views.push(json!({"buffer": 0, "byteOffset": start, "byteLength": 8}));
    views.push(json!({"buffer": 0, "byteOffset": start + 8, "byteLength": 24}));
    let accessors = json["accessors"].as_array_mut().unwrap();
    accessors.push(
        json!({"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}),
    );
    accessors.push(json!({"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC3"}));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    json["nodes"][0]["name"] = json!("cube");
    json["animations"] = json!([{
        "name": "Slide",
        "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
        "samplers": [{"input": 3, "output": 4}]
    }]);
    put_content(place, glb_of(&json, bin))
}

/// Applies the board `slide` of session `s1` on the canvas of `place`: a view of the cube `model` of
/// [`put_sliding_cube`] playing its animation `name` on the clock `c`, at tempo 60, seen from in front.
fn apply_slide(place: &Place, model: &str, name: &str) -> Output {
    let document = json!({"title": "Slide", "clocks": {"c": {"tempo": 60}},
        "items": [{"id": "cube", "content": {"kind": "scene", "size": [320, 200], "background": "#203040",
            "ground": false, "tonemapping": false,
            "camera": {"yaw": 0, "pitch": 0, "distance": 6, "target": [1, 0, 0]},
            "nodes": [{"model": model, "animation": {"name": name, "clock": "c"}}]}}]});
    let file = place.dir.join("slide.json");
    fs::write(&file, document.to_string()).unwrap();
    place.run(&[
        "board",
        "apply",
        "slide",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ])
}

/// Where the red cube's pixels stand across `frame`, on average, from its left.
fn red_middle(frame: &image::RgbImage) -> f64 {
    let xs: Vec<u32> = frame
        .enumerate_pixels()
        .filter(|(_, _, pixel)| {
            pixel.0[0] >= pixel.0[1].saturating_add(60)
                && pixel.0[0] >= pixel.0[2].saturating_add(60)
        })
        .map(|(x, _, _)| x)
        .collect();
    assert!(xs.len() > 500, "the cube shows: {} pixels", xs.len());
    xs.iter().map(|x| f64::from(*x)).sum::<f64>() / xs.len() as f64
}

/// How many pixels of `one` and `other`, of one size, differ by more than [`STEPS`] in a channel.
fn differ(one: &image::RgbImage, other: &image::RgbImage) -> usize {
    one.pixels()
        .zip(other.pixels())
        .filter(|(ours, theirs)| {
            ours.0
                .iter()
                .zip(theirs.0)
                .any(|(ours, theirs)| ours.abs_diff(theirs) > STEPS)
        })
        .count()
}

/// The snapshot of session `s1`'s board `board`, kept as `name` in the test's place, at the size of the window a
/// canvas that renders without one draws as, 1280x800.
fn board_shot(place: &Place, board: &str, name: &str) -> image::RgbImage {
    let out = place.dir.join(name);
    let taken = place.run(&[
        "snapshot",
        board,
        "--out",
        out.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    picture(&out, 1280, 800)
}

#[test]
fn a_deck_of_three_pages_turns_as_its_page_value_is_set_and_only_the_page_that_shows_takes_a_click()
{
    let place = Place::rendering("deck");
    place.watch(pid(result(&place.run(&["start"]))));
    let pages = [
        (0, "# One\n\nThe first slide."),
        (1, "## Two\n\nThe second, with more to say about it."),
        (2, "### Three\n\n- the last\n- slide"),
    ];
    let mut items = Vec::new();
    for (number, words) in pages {
        items.push(json!({"id": format!("words{number}"), "content": {"kind": "markdown", "markdown": words}}));
        items.push(json!({"id": format!("go{number}"), "content": {"kind": "button", "label": format!("Go {number}"), "value": "goes"}}));
    }
    let document = json!({
        "title": "Deck",
        "items": items,
        "state": {"slide": 0, "goes": 0},
        "layout": {"pages": [
            {"column": [{"item": "words0"}, {"item": "go0"}]},
            {"column": [{"item": "words1"}, {"item": "go1"}]},
            {"column": [{"item": "words2"}, {"item": "go2"}]}
        ], "page": "slide", "id": "deck"}
    });
    let file = place.dir.join("deck.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "deck",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);
    let turn = |slide: &str| {
        let set = place.run(&[
            "state",
            "set",
            "deck",
            &format!("slide={slide}"),
            "--session",
            "s1",
        ]);
        assert!(set.is_ok(), "{:?}", set.answer());
    };

    let first = board_shot(&place, "deck", "page0.png");
    turn("1");
    let second = board_shot(&place, "deck", "page1.png");
    // The stand-in clicks the button on the page that shows, and cannot reach the one on a page that does not.
    let pressed = stand_in(&place, "deck", json!([{"click": "go1"}]));
    let elsewhere = stand_in_fails(&place, "deck", json!([{"click": "go0"}]));
    turn("2");
    let third = board_shot(&place, "deck", "page2.png");
    // Past the end shows the last page, and the first page again shows as it did.
    turn("7");
    let past = board_shot(&place, "deck", "page7.png");
    turn("0");
    let again = board_shot(&place, "deck", "page0-again.png");
    let revision =
        result(&place.run(&["board", "list", "--session", "s1"]))["boards"][0]["revision"].clone();

    for (one, other, what) in [
        (&first, &second, "the first and the second page"),
        (&second, &third, "the second and the third page"),
        (&first, &third, "the first and the third page"),
    ] {
        let differs = differ(one, other);
        assert!(differs > 200, "{differs} pixels differ between {what}");
    }
    assert!(
        differ(&third, &past) < 10,
        "a value past the end shows the last page"
    );
    assert!(
        differ(&first, &again) < 10,
        "the first page shows as it did"
    );
    assert_eq!(pressed, json!({"slide": 1, "goes": 1}));
    assert_eq!(elsewhere.code, Code::BadRequest);
    assert!(
        elsewhere
            .message
            .starts_with("input[0]: the control `go0` is not drawn on the stand-in's page of 1280x800: it is on a page"),
        "{}",
        elsewhere.message
    );
    assert_eq!(
        revision, 1,
        "turning a page is setting a value, no revision"
    );
}

#[test]
fn a_long_feed_scrolls_between_a_header_and_a_footer_that_stay_and_the_stand_in_scrolls_it_to_its_end()
 {
    let place = Place::rendering("feed");
    place.watch(pid(result(&place.run(&["start"]))));
    let (head, foot, first, last) = (
        noise(160, 40, 11),
        noise(160, 40, 12),
        noise(96, 64, 13),
        noise(96, 64, 14),
    );
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    for (name, image) in [
        ("head.png", &head),
        ("foot.png", &foot),
        ("first.png", &first),
        ("last.png", &last),
    ] {
        fs::write(file(name), png_of(image)).unwrap();
    }
    let mut items = vec![
        json!({"id": "head", "content": {"kind": "image", "file": path("head.png")}}),
        json!({"id": "first", "content": {"kind": "image", "file": path("first.png")}}),
    ];
    let mut posts = vec![json!({"item": "first"})];
    for number in 0..40 {
        items.push(json!({"id": format!("post{number}"), "content": {"kind": "text", "text": format!("Post number {number} of the feed")}}));
        posts.push(json!({"item": format!("post{number}")}));
    }
    items.push(json!({"id": "last", "content": {"kind": "image", "file": path("last.png")}}));
    items.push(
        json!({"id": "more", "content": {"kind": "button", "label": "More", "value": "more"}}),
    );
    items.push(json!({"id": "foot", "content": {"kind": "image", "file": path("foot.png")}}));
    posts.push(json!({"item": "last"}));
    posts.push(json!({"item": "more"}));
    let document = json!({
        "title": "Feed",
        "items": items,
        "state": {"more": 0},
        "layout": {"column": [{"item": "head"}, {"scroll": {"column": posts}, "id": "feed"}, {"item": "foot"}]}
    });
    fs::write(file("feed.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "feed",
        "--file",
        &path("feed.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);

    let before = board_shot(&place, "feed", "feed.png");
    // The button at the feed's end is out of sight, below the region's end, until the stand-in scrolls to it.
    let hidden = stand_in_fails(&place, "feed", json!([{"click": "more"}]));
    let scrolled = stand_in(
        &place,
        "feed",
        json!([{"scroll": "first", "by": [0, 100_000]}, {"click": "more"}]),
    );
    let after = board_shot(&place, "feed", "feed-after.png");
    let events = result(&place.run(&["events", "--since", "0", "--session", "s1"])).clone();

    let at = |part: &image::RgbImage, what: &str| -> (u32, u32) {
        let found = find(&before, part);
        assert_eq!(found.len(), 1, "{what} at {found:?}");
        (found[0].0, found[0].1)
    };
    let (head_at, foot_at, first_at) = (
        at(&head, "the header"),
        at(&foot, "the footer"),
        at(&first, "the first post"),
    );
    eprintln!("header at {head_at:?}, first post at {first_at:?}, footer at {foot_at:?}");
    // The header under the board's heading, at the top; the footer at the bottom, within the panel's margin and the
    // spacing after it; the feed between them, cut: its last post is not in the picture.
    assert!(head_at.1 < 120, "the header at the top: {head_at:?}");
    assert!(
        foot_at.1 + 40 <= 800 && foot_at.1 + 40 > 800 - 24,
        "the footer at the bottom: {foot_at:?}"
    );
    assert!(
        head_at.1 + 40 <= first_at.1 && first_at.1 + 64 <= foot_at.1,
        "the feed between them"
    );
    assert!(
        find(&before, &last).is_empty(),
        "the feed is cut: its last post is out of sight"
    );
    assert_eq!(hidden.code, Code::BadRequest);
    assert!(
        hidden
            .message
            .starts_with("input[0]: the control `more` is out of sight"),
        "{}",
        hidden.message
    );
    assert_eq!(scrolled, json!({"more": 1}));
    let pressed = events["events"].as_array().unwrap();
    assert_eq!(pressed.len(), 1, "{events}");
    assert_eq!(
        (
            &pressed[0]["kind"],
            &pressed[0]["by"],
            &pressed[0]["payload"]["item"]
        ),
        (&json!("press"), &json!("stand_in"), &json!("more")),
        "{events}"
    );
    // A snapshot draws a scrolling region from its top, whatever the stand-in's page scrolled.
    assert!(
        differ(&before, &after) < 10,
        "the picture after the scroll is not the one before"
    );
}

#[test]
fn a_board_turns_its_pages_and_sends_by_itself_as_the_stand_in_clicks_types_and_presses_its_keys() {
    let place = Place::rendering("actions");
    place.watch(pid(result(&place.run(&["start"]))));
    let document = json!({
        "title": "Deck",
        "items": [
            {"id": "one", "content": {"kind": "markdown", "markdown": "# One\n\nThe first slide."}},
            {"id": "two", "content": {"kind": "markdown", "markdown": "## Two\n\nThe second, with more to say about it."}},
            {"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "slide", "min": 0, "max": 1}]},
            {"id": "ask", "content": {"kind": "field", "label": "Ask", "value": "question"},
             "do": [{"send": "asked", "values": ["question"]}, {"set": {"question": ""}}]}
        ],
        "layout": {"column": [
            {"pages": [{"item": "one"}, {"item": "two"}], "page": "slide"},
            {"item": "next"},
            {"item": "ask"}
        ]},
        "state": {"slide": 0, "question": ""},
        "keys": {"ArrowLeft": [{"step": "slide", "by": -1, "min": 0}]},
        "when": [{"changes": "slide", "do": [{"send": "turned", "values": ["slide"]}]}]
    });
    let file = place.dir.join("deck.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "deck",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());

    let first = board_shot(&place, "deck", "page1.png");
    let clicked = stand_in(&place, "deck", json!([{"click": "next"}]));
    let second = board_shot(&place, "deck", "page2.png");
    let sent = stand_in(
        &place,
        "deck",
        json!([{"click": "ask"}, {"type": "Why two?"}, {"key": "Enter"}]),
    );
    let keyed = stand_in(&place, "deck", json!([{"key": "ArrowLeft"}]));
    let back = board_shot(&place, "deck", "page1-again.png");
    // The agent turns the page as well, which sets off the `when`, by the agent, and shows the second page again.
    let set = place.run(&["state", "set", "deck", "slide=1", "--session", "s1"]);
    assert!(set.is_ok(), "{:?}", set.answer());
    let set_again = board_shot(&place, "deck", "page2-set.png");
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    assert_eq!(clicked, json!({"slide": 1, "question": ""}));
    assert_eq!(
        sent,
        json!({"slide": 1, "question": ""}),
        "sent, then cleared"
    );
    assert_eq!(keyed, json!({"slide": 0, "question": ""}));
    let differs = differ(&first, &second);
    assert!(
        differs > 200,
        "{differs} pixels differ between the first and the second page"
    );
    assert!(
        differ(&second, &set_again) < 10,
        "the click showed the second page"
    );
    assert!(
        differ(&first, &back) < 10,
        "the key showed the first page again"
    );
    let seen: Vec<(Value, Value, Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            (
                event["by"].clone(),
                event["kind"].clone(),
                event["payload"].clone(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                json!("stand_in"),
                json!("send"),
                json!({"what": "turned", "values": {"slide": 1}, "when": "slide"})
            ),
            (
                json!("stand_in"),
                json!("send"),
                json!({"what": "asked", "values": {"question": "Why two?"}, "item": "ask", "label": "Ask"})
            ),
            (
                json!("stand_in"),
                json!("send"),
                json!({"what": "turned", "values": {"slide": 0}, "when": "slide"})
            ),
            (
                json!("agent"),
                json!("send"),
                json!({"what": "turned", "values": {"slide": 1}, "when": "slide"})
            ),
        ],
        "no press for a button with a `do`, and each send by what set it off"
    );
}

#[test]
fn live_properties_follow_the_values_as_the_stand_in_drives_them_and_a_faulty_one_is_told_alike_by_both_sides()
 {
    let place = Place::rendering("live");
    place.watch(pid(result(&place.run(&["start"]))));
    let v = |name: &str| json!({"value": name});
    let document = json!({
        "title": "Live",
        "items": [
            {"id": "more", "content": {"kind": "toggle", "label": "More", "value": "more"}},
            {"id": "note", "content": {"kind": "text", "text": "A note that shows while More is ticked."},
             "do": [{"toggle": "more"}], "live": {"shown": v("more")}},
            {"id": "add", "content": {"kind": "button", "label": "Add", "value": "count"},
             "live": {"label": {"format": ["Add ({} so far)", v("count")]}}},
            {"id": "extra", "content": {"kind": "markdown", "markdown": "# Two or more"}},
            {"id": "name", "content": {"kind": "field", "label": "Name", "value": "name"}},
            {"id": "send", "content": {"kind": "button", "label": "Send"},
             "do": [{"send": "named", "values": ["name"]}, {"set": {"sent": {"add": [v("sent"), 1]}}}],
             "live": {"enabled": {"ne": [v("name"), ""]}}}
        ],
        "layout": {"column": [
            {"item": "more"}, {"item": "note"}, {"item": "add"},
            {"row": [{"item": "extra"}], "live": {"shown": {"ge": [v("count"), 2]}}},
            {"item": "name"}, {"item": "send"}
        ]},
        "state": {"more": false, "count": 0, "name": "", "sent": 0}
    });
    let file = place.dir.join("live.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "live",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());

    let start = board_shot(&place, "live", "start.png");
    let hidden = stand_in_fails(&place, "live", json!([{"click": "note"}]));
    let disabled = stand_in_fails(&place, "live", json!([{"click": "send"}]));
    let shown = stand_in(&place, "live", json!([{"click": "more"}]));
    let with_note = board_shot(&place, "live", "note.png");
    let counted = stand_in(&place, "live", json!([{"click": "add"}, {"click": "add"}]));
    let two = board_shot(&place, "live", "two.png");
    // A step before it enables the button, as the stand-in types the name: the click is checked as it runs.
    let named = stand_in(
        &place,
        "live",
        json!([{"click": "name"}, {"type": "Ada"}, {"click": "send"}]),
    );
    let enabled = board_shot(&place, "live", "enabled.png");
    // A click on the note hides it, and a click after that one meets it not drawn.
    let hidden_after = stand_in_fails(
        &place,
        "live",
        json!([{"click": "note"}, {"click": "note"}]),
    );
    let again = board_shot(&place, "live", "again.png");
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    assert_eq!(hidden.code, Code::BadRequest);
    assert!(
        hidden.message.starts_with(
            "input[0]: the control `note` is not drawn on the stand-in's page of 1280x800: its live `shown`"
        ),
        "{}",
        hidden.message
    );
    assert_eq!(disabled.code, Code::BadRequest);
    assert!(
        disabled
            .message
            .starts_with("input[0]: the control `send` is not enabled"),
        "{}",
        disabled.message
    );
    assert_eq!(
        shown,
        json!({"more": true, "count": 0, "name": "", "sent": 0})
    );
    assert_eq!(
        counted,
        json!({"more": true, "count": 2, "name": "", "sent": 0})
    );
    assert_eq!(
        named,
        json!({"more": true, "count": 2, "name": "Ada", "sent": 1})
    );
    assert!(
        hidden_after
            .message
            .starts_with("input[1]: the control `note` is not drawn")
            && hidden_after.message.contains("its live `shown`"),
        "{}",
        hidden_after.message
    );
    let values = result(&place.run(&["state", "get", "live", "--session", "s1"]))["state"].clone();
    assert_eq!(values["more"], false, "the first click ran: {values}");
    for (one, other, what) in [
        (&start, &with_note, "the note shown"),
        (
            &with_note,
            &two,
            "the label at 2 and the row of two or more",
        ),
        (&two, &enabled, "the name typed and the button enabled"),
        (&enabled, &again, "the note hidden again"),
    ] {
        let differs = differ(one, other);
        assert!(differs > 100, "{differs} pixels differ with {what}");
    }
    let said: Vec<(Value, Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| (event["kind"].clone(), event["payload"]["label"].clone()))
        .collect();
    assert_eq!(
        said,
        [
            (json!("press"), json!("Add (0 so far)")),
            (json!("press"), json!("Add (1 so far)")),
            (json!("send"), json!("Send")),
        ],
        "a press carries the label it showed: {events}"
    );

    // A document with faulty live properties and expressions: the command line tells the problems it finds before
    // it sends, and the canvas, sent the same document, tells the same ones in the same order.
    let mut deep = v("more");
    for _ in 0..16 {
        deep = json!({"not": deep});
    }
    let faulty = json!({
        "title": "Faulty",
        "items": [
            {"id": "a", "content": {"kind": "text", "text": "a"}, "live": {"label": "x"}},
            {"id": "b", "content": {"kind": "button", "label": "B", "value": "count"}, "live": {"label": {"add": [1, 2]}}},
            {"id": "c", "content": {"kind": "toggle", "value": "more"}, "live": {"enabled": v("ghost")}},
            {"id": "d", "content": {"kind": "text", "text": "d"}, "live": {"title": {"format": ["{} {}", 1]}}},
            {"id": "e", "content": {"kind": "text", "text": "e"}, "live": {"shown": deep}},
            {"id": "f", "content": {"kind": "button", "label": "F"}, "do": [{"set": {"count": {"format": ["{}", 1]}}}]},
            {"id": "g", "content": {"kind": "text", "text": "g"}, "live": {"caption": {"choose": [v("count"), "a", "b"]}}}
        ],
        "layout": {"column": [{"item": "a"}, {"item": "b"}, {"item": "g", "live": {"shown": v("name")}}]},
        "state": {"more": false, "count": 0, "name": ""}
    });
    // And 16 items of a `shown` of 256 nodes each, which take the board's expressions past their cap together, 4,096,
    // at the last of them: told last, after every other problem.
    let mut faulty = faulty;
    let wide = json!({"and": vec![v("more"); 255]});
    for number in 0..16 {
        faulty["items"].as_array_mut().unwrap().push(json!({
            "id": format!("h{number}"), "content": {"kind": "text", "text": "h"}, "live": {"shown": wide}
        }));
    }
    let by_command_line = told_by_command_line(&place, "faulty", &faulty);
    let by_canvas = told_by_canvas(&place, "faulty", &faulty);

    let places: Vec<(&str, Code)> = by_canvas
        .iter()
        .map(|(at, _, code, _)| (at.as_str(), *code))
        .collect();
    assert_eq!(
        places,
        [
            ("items[0]", Code::BadContent),
            ("items[3]", Code::BadDocument),
            ("items[4]", Code::TooLarge),
            ("items[5].do[0].set.count", Code::BadDocument),
            ("items[1].live.label", Code::BadDocument),
            ("items[2].live.enabled", Code::NoSuchState),
            ("items[6].live.caption", Code::BadDocument),
            ("layout", Code::BadDocument),
            ("items[22].live.shown", Code::TooLarge),
        ],
        "{by_canvas:#?}"
    );
    assert_eq!(
        by_canvas.last().unwrap().3,
        "the board's expressions hold 4107 nodes together, past the 4096 a board's expressions hold, and this one, \
         of 256, takes them past it",
        "those of the items with no problem of their own, the layout's node's among them"
    );
    assert_eq!(by_command_line, by_canvas);
    let boards = result(&place.run(&["board", "list", "--session", "s1"]))["boards"].clone();
    assert_eq!(
        boards.as_array().unwrap().len(),
        1,
        "the faulty board was not made: {boards}"
    );
}

/// What a problem says: where, of which item, its code and its message.
type Told = (String, Option<String>, Code, String);

/// The problems of `failure`, in its order.
fn told(failure: &symbios_canvas_protocol::Failure) -> Vec<Told> {
    failure
        .problems
        .iter()
        .map(|problem| {
            (
                problem.at.clone(),
                problem.item.as_ref().map(|item| item.as_str().to_owned()),
                problem.code,
                problem.message.clone(),
            )
        })
        .collect()
}

/// The problems the command line tells, before it sends anything, of `document`, put up as session `s1`'s board
/// `board` from a file in the test's place.
fn told_by_command_line(place: &Place, board: &str, document: &Value) -> Vec<Told> {
    let file = place.dir.join(format!("{board}.json"));
    fs::write(&file, document.to_string()).unwrap();
    let line = [
        "board",
        "apply",
        board,
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ];
    match place.run(&line).answer() {
        Answer::Failed(failure) => told(failure),
        Answer::Done(result) => panic!("done: {result}"),
    }
}

/// The problems the canvas tells of `document`, sent to it as it is, as session `s1`'s board `board`, in one
/// `board_apply` call.
fn told_by_canvas(place: &Place, board: &str, document: &Value) -> Vec<Told> {
    let mut request = document.clone();
    request["command"] = json!("board_apply");
    request["board"] = json!(board);
    let call: Call = serde_json::from_value(
        json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": request}),
    )
    .unwrap();
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Failed(failure) => told(&failure),
        Answer::Done(result) => panic!("done: {result}"),
    }
}

/// The dark theme's accent colour, its selection's, in which a marked item's frame and an image's marks are drawn.
const ACCENT: [u8; 3] = [192, 222, 255];

/// Whether `pixel` shows the accent colour, give or take the steps of a line's soft edge.
fn accent(pixel: &image::Rgb<u8>) -> bool {
    pixel
        .0
        .iter()
        .zip(ACCENT)
        .all(|(ours, theirs)| ours.abs_diff(theirs) <= 24)
}

/// How many rows of an image drawn at `at`, `height` pixels high, show the accent colour in the 6 pixels left of
/// it, where the frame of a marked item runs, a few points off its place.
fn framed_rows(picture: &image::RgbImage, at: (u32, u32), height: u32) -> usize {
    (at.1..at.1 + height)
        .filter(|&y| (at.0.saturating_sub(6)..at.0).any(|x| accent(picture.get_pixel(x, y))))
        .count()
}

/// The part of `picture` from its row `row` down.
fn below(picture: &image::RgbImage, row: u32) -> image::RgbImage {
    image::imageops::crop_imm(picture, 0, row, picture.width(), picture.height() - row).to_image()
}

/// The smallest box round the pixels of `one` and `other`, of one size, that differ by more than [`STEPS`] in a
/// channel, as `[left, top, right, bottom]`, its right and bottom pixels in it; `None` when none does.
fn differing_box(one: &image::RgbImage, other: &image::RgbImage) -> Option<[u32; 4]> {
    one.enumerate_pixels()
        .filter(|(x, y, ours)| {
            ours.0
                .iter()
                .zip(other.get_pixel(*x, *y).0)
                .any(|(ours, theirs)| ours.abs_diff(theirs) > STEPS)
        })
        .fold(None, |found, (x, y, _)| {
            Some(match found {
                None => [x, y, x, y],
                Some([left, top, right, bottom]) => {
                    [left.min(x), top.min(y), right.max(x), bottom.max(y)]
                }
            })
        })
}

#[test]
fn a_click_on_an_image_tells_the_agent_which_pixel_was_picked_and_marks_show_the_person_which_one_and_where()
 {
    let place = Place::rendering("pick");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    let names = ["one", "two", "three"];
    let (width, height) = (160, 100);
    let pictures: Vec<image::RgbImage> =
        (0..3).map(|seed| noise(width, height, 20 + seed)).collect();
    for (name, picture) in names.iter().zip(&pictures) {
        fs::write(file(&format!("{name}.png")), png_of(picture)).unwrap();
    }
    let v = |name: &str| json!({"value": name});
    // Each image picks itself as it is clicked and tells the agent, and is framed while it is the one picked.
    let items: Vec<Value> = names
        .iter()
        .zip(["One", "Two", "Three"])
        .map(|(name, title)| {
            json!({
                "id": name,
                "title": title,
                "content": {"kind": "image", "file": path(&format!("{name}.png")), "alt": "noise"},
                "do": [{"set": {"picked": name}}, {"send": "picked", "values": ["picked"]}],
                "live": {"mark": {"eq": [v("picked"), name]}}
            })
        })
        .collect();
    let document = json!({
        "title": "Which one?",
        "items": items,
        "layout": {"column": [{"item": "one"}, {"item": "two"}, {"item": "three"}]},
        "state": {"picked": ""}
    });
    fs::write(file("pick.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "pick",
        "--file",
        &path("pick.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let patch = |name: &str, changes: &Value| {
        fs::write(file(name), changes.to_string()).unwrap();
        let patched = place.run(&[
            "board",
            "patch",
            "pick",
            "--file",
            &path(name),
            "--session",
            "s1",
        ]);
        result(&patched)["changed"].clone()
    };
    let board = || result(&place.run(&["board", "get", "pick", "--session", "s1"])).clone();

    let before = board_shot(&place, "pick", "before.png");
    // Of an image with a `do`, the stand-in's `at`, [x / (width - 1), y / (height - 1)], names the middle of the
    // pixel [x, y], at any scale.
    let picked = stand_in(
        &place,
        "pick",
        json!([{"click": "two", "at": [120.0 / 159.0, 33.0 / 99.0]}]),
    );
    let framed = board_shot(&place, "pick", "framed.png");
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let marks = json!([
        {"at": [20.0, 30.0], "size": [60.0, 40.0], "label": "this corner"},
        {"at": [150.0, 50.0]}
    ]);
    let given = patch(
        "give.json",
        &json!([{"set": {"item": "three", "marks": marks}}]),
    );
    let marked = board_shot(&place, "pick", "marked.png");
    let with_marks = board();
    let taken = patch(
        "take.json",
        &json!([{"set": {"item": "three", "marks": null}}]),
    );
    let unmarked = board_shot(&place, "pick", "unmarked.png");
    let without = board();

    assert_eq!(picked, json!({"picked": "two"}));
    let seen: Vec<(Value, Value, Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            (
                event["by"].clone(),
                event["kind"].clone(),
                event["payload"].clone(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [(
            json!("stand_in"),
            json!("send"),
            json!({"what": "picked", "values": {"picked": "two"}, "item": "two", "label": "Two", "point": [120, 33]})
        )],
        "the pixel of the stored image the spot names"
    );

    // Where each image is: one under another, at its own size, before the click and after it.
    let at: Vec<(u32, u32)> = pictures
        .iter()
        .map(|picture| {
            let found = find(&before, picture);
            assert_eq!(found.len(), 1, "{found:?}");
            (found[0].0, found[0].1)
        })
        .collect();
    assert!(at[0].1 < at[1].1 && at[1].1 < at[2].1, "{at:?}");
    for (picture, at) in pictures.iter().zip(&at) {
        let found: Vec<(u32, u32)> = find(&framed, picture)
            .iter()
            .map(|(x, y, _)| (*x, *y))
            .collect();
        assert_eq!(found, [*at], "the frame is round the item, not over it");
    }
    let rows = |picture: &image::RgbImage| -> Vec<usize> {
        at.iter()
            .map(|at| framed_rows(picture, *at, height))
            .collect()
    };
    assert_eq!(rows(&before), [0, 0, 0], "none is picked yet");
    assert_eq!(
        rows(&framed),
        [0, 100, 0],
        "the second is framed, beside each row of its image, and the others are not"
    );
    let [left, top, right, bottom] = differing_box(&before, &framed).expect("the frame shows");
    eprintln!("the frame: ({left}, {top}) to ({right}, {bottom}); the images at {at:?}");
    // Round what the item draws, its title and its picture, not across the board (canvas #59).
    assert!(
        left < at[1].0 && right > at[1].0 + width && right < at[1].0 + width + 10,
        "round the picture, from {} to {}: {left} to {right}",
        at[1].0,
        at[1].0 + width
    );
    assert!(
        top > at[0].1 + height && bottom < at[2].1,
        "between the first image and the third: {top} to {bottom}, the images at {at:?}"
    );

    // The marks the agent gives the third image, drawn over it and cut at its edges, and taken away again.
    assert_eq!((given, taken), (json!(true), json!(true)));
    assert_eq!(with_marks["items"][2]["marks"], marks);
    assert_eq!(without["items"][2].get("marks"), None, "{without}");
    let (x, y) = at[2];
    // A patch moves the board's revision on, which the head of its page says: the pictures are held against each
    // other from the first image's top down.
    let head = at[0].1;
    let [left, top, right, bottom] =
        differing_box(&below(&framed, head), &below(&marked, head)).expect("the marks show");
    let (top, bottom) = (top + head, bottom + head);
    eprintln!("the marks: ({left}, {top}) to ({right}, {bottom}); the third image at ({x}, {y})");
    assert!(
        left >= x && top >= y && right < x + width && bottom < y + height,
        "within the image: ({left}, {top}) to ({right}, {bottom}), the image at ({x}, {y})"
    );
    assert!(find(&marked, &pictures[2]).is_empty(), "drawn over it");
    assert!(
        (y + 26..y + 34).any(|row| accent(marked.get_pixel(x + 50, row))),
        "the rectangle's top edge crosses the image's column 50 at its row 30"
    );
    assert!(
        (x + 134..x + 142).any(|column| accent(marked.get_pixel(column, y + 50))),
        "the ring's left side crosses the image's row 50 at its column 138"
    );
    let words = (y + 74..y + height)
        .flat_map(|row| (x + 20..x + width).map(move |column| (column, row)))
        .filter(|&(column, row)| {
            let ([red, _, blue], [_, _, was]) = (
                marked.get_pixel(column, row).0,
                framed.get_pixel(column, row).0,
            );
            blue.abs_diff(was) > STEPS && blue > 128 && blue > red
        })
        .count();
    assert!(
        words > 20,
        "{words} light pixels of the words under the rectangle"
    );
    assert!(
        differ(&below(&framed, head), &below(&unmarked, head)) < 10,
        "the second patch took them away"
    );

    // A document whose marks have problems: the command line tells them before it sends, and the canvas, sent the
    // same document with its images named by their hashes, tells the same ones in the same order.
    let faulty = |image: &dyn Fn(usize) -> Value| {
        json!({
            "title": "Faulty marks",
            "items": [
                {"id": "a", "content": {"kind": "text", "text": "a"}, "marks": [{"at": [1, 1]}]},
                {"id": "b", "content": image(0), "marks": [{"at": [-1, 0]}]},
                {"id": "c", "content": image(1), "marks": [{"at": [0, 0], "size": [0, 5]}]},
                {"id": "d", "content": image(2), "marks": vec![json!({"at": [0, 0]}); 101]},
                {"id": "e", "content": image(0), "marks": [{"at": [0, 0], "label": "x".repeat(4097)}]},
                {"id": "f", "content": image(1), "live": {"mark": v("picked")}},
                {"id": "g", "content": {"kind": "text", "text": "g"}, "live": {"label": "x"},
                 "marks": [{"at": [0, 0]}]},
                {"id": "h", "content": image(2), "mark": true,
                 "marks": [{"at": [0, 0], "size": [8, 8], "label": "fine"}]}
            ],
            "layout": {"column": [{"item": "h"}]},
            "state": {"picked": ""}
        })
    };
    let by_command_line = told_by_command_line(
        &place,
        "faulty",
        &faulty(&|index| json!({"kind": "image", "file": path(&format!("{}.png", names[index]))})),
    );
    let by_canvas = told_by_canvas(
        &place,
        "faulty",
        &faulty(
            &|index| json!({"kind": "image", "hash": with_marks["items"][index]["content"]["hash"]}),
        ),
    );
    let places: Vec<(&str, Code)> = by_canvas
        .iter()
        .map(|(at, _, code, _)| (at.as_str(), *code))
        .collect();
    assert_eq!(
        places,
        [
            ("items[0]", Code::BadContent),
            ("items[1]", Code::BadContent),
            ("items[2]", Code::BadContent),
            ("items[3]", Code::TooLarge),
            ("items[4]", Code::TooLarge),
            ("items[6]", Code::BadContent),
            ("items[5].live.mark", Code::BadDocument),
        ],
        "{by_canvas:#?}"
    );
    assert!(
        by_canvas[5]
            .3
            .starts_with("a text item has no live property `label`"),
        "an item's live is checked before its marks: {}",
        by_canvas[5].3
    );
    assert_eq!(by_command_line, by_canvas);
    let boards = result(&place.run(&["board", "list", "--session", "s1"]))["boards"].clone();
    assert_eq!(
        boards.as_array().unwrap().len(),
        1,
        "the faulty board was not made: {boards}"
    );
}

#[test]
fn a_compare_boards_snapshot_shows_the_after_picture_right_of_the_wipe_wherever_the_state_puts_it()
{
    let place = Place::rendering("compare");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    let (width, height) = (160, 100);
    let before = noise(width, height, 41);
    let after = noise(width, height, 42);
    fs::write(file("before.png"), png_of(&before)).unwrap();
    fs::write(file("after.png"), png_of(&after)).unwrap();

    let put = place.run(&[
        "compare",
        "cmp",
        &path("before.png"),
        &path("after.png"),
        "--session",
        "s1",
    ]);
    let compare = &result(&put)["compare"];
    assert_eq!(compare["value"], "wipe", "{compare}");
    assert_eq!(compare["size"], json!([160.0, 100.0]));
    let shot = |name: &str, wipe: Option<&str>| {
        let out = path(name);
        let mut line = vec!["snapshot", "cmp", "--out", &out, "--session", "s1"];
        if let Some(wipe) = wipe {
            line.extend(["--state", wipe]);
        }
        let taken = place.run(&line);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        picture(&file(name), 1280, 800)
    };
    let shots = [
        (0.25, shot("quarter.png", Some("wipe=0.25"))),
        (0.5, shot("half.png", None)),
        (0.75, shot("three-quarters.png", Some("wipe=0.75"))),
    ];
    // A snapshot draws the board at the value it is given and moves nothing: the value stands at its start.
    assert_eq!(
        result(&place.run(&["state", "get", "cmp", "--session", "s1"]))["state"],
        json!({"wipe": 0.5})
    );

    // The pictures' top left corner: where the before's left edge shows, below the labels, on the first shot.
    let edge = image::imageops::crop_imm(&before, 0, 50, 30, 50).to_image();
    let found = find(&shots[0].1, &edge);
    assert_eq!(found.len(), 1, "{found:?}");
    let (left, top) = (found[0].0, found[0].1 - 50);
    for (wipe, shot) in &shots {
        // Each column of the pictures' lower half, below the labels: the before's left of the line, the after's
        // right of it, a pixel at the line itself either.
        let line = wipe * f64::from(width);
        for x in 0..width {
            let column = |picture: &image::RgbImage| {
                (50..height).all(|y| {
                    let (ours, theirs) =
                        (shot.get_pixel(left + x, top + y), picture.get_pixel(x, y));
                    ours.0
                        .iter()
                        .zip(theirs.0)
                        .all(|(a, b)| a.abs_diff(b) <= STEPS)
                })
            };
            let at = f64::from(x);
            if at + 1.0 < line {
                assert!(column(&before), "at {wipe}, column {x} is the before's");
            } else if at > line + 1.0 {
                assert!(column(&after), "at {wipe}, column {x} is the after's");
            } else {
                assert!(column(&before) || column(&after), "at {wipe}, column {x}");
            }
        }
    }
}

#[test]
fn a_compare_of_two_full_hd_renders_on_a_narrower_canvas_narrows_them_whole_line_labels_and_slider_with_them()
 {
    let place = Place::rendering("compare-hd");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    const RED: [u8; 3] = [220, 30, 30];
    const BLUE: [u8; 3] = [30, 30, 220];
    for (name, colour) in [("red.png", RED), ("blue.png", BLUE)] {
        let solid = image::RgbImage::from_pixel(1920, 1080, image::Rgb(colour));
        fs::write(file(name), png_of(&solid)).unwrap();
    }

    // Two renders of 1,920 points on a canvas of 1,280: the layers reach past their room.
    let put = place.run(&[
        "compare",
        "hd",
        &path("red.png"),
        &path("blue.png"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&put)["compare"]["size"], json!([1920.0, 1080.0]));
    let out = path("hd.png");
    let taken = place.run(&["snapshot", "hd", "--out", &out, "--session", "s1"]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    let shot = picture(&file("hd.png"), 1280, 800);

    let near = |pixel: &image::Rgb<u8>, colour: [u8; 3]| {
        pixel.0.iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 6)
    };
    let rows: Vec<u32> = (0..shot.height())
        .filter(|&y| {
            (0..shot.width())
                .any(|x| near(shot.get_pixel(x, y), RED) || near(shot.get_pixel(x, y), BLUE))
        })
        .collect();
    let (top, bottom) = (rows[0], *rows.last().unwrap());
    // A row in the pictures' lower half, below the labels: the before's columns, then the after's.
    let y = (top + bottom) / 2 + 20;
    let of = |colour| -> Vec<u32> {
        (0..shot.width())
            .filter(|&x| near(shot.get_pixel(x, y), colour))
            .collect()
    };
    let (red, blue) = (of(RED), of(BLUE));
    let (left, right) = (red[0], *blue.last().unwrap());
    assert!(
        *red.last().unwrap() + 3 >= blue[0] && *red.last().unwrap() < blue[0],
        "the after follows the before at the line: {:?} {:?}",
        (red[0], red.last()),
        (blue[0], blue.last())
    );
    assert!(
        red.len().abs_diff(blue.len()) <= 3,
        "at 0.5 the line stands at the middle of what shows: {} and {}",
        red.len(),
        blue.len()
    );
    assert!(
        right + 1 + left >= shot.width() - 2 && right < shot.width(),
        "the after reaches the board's right margin, as the before its left: {left} to {right}"
    );
    // Whole, keeping its shape: as tall as 1,080 of 1,920 of its width.
    let wide = f64::from(right - left + 1);
    let tall = f64::from(bottom - top + 1);
    assert!(
        (tall - wide * 1080.0 / 1920.0).abs() <= 3.0,
        "{wide} by {tall}"
    );

    // Both labels' white words over their patches, near the pictures' upper corners.
    let bright = |x: u32, y: u32| shot.get_pixel(x, y).0.iter().all(|channel| *channel > 170);
    let words_in = |from: u32, to: u32| {
        (top..top + 48)
            .flat_map(|y| (from..to).map(move |x| (x, y)))
            .filter(|&(x, y)| bright(x, y))
            .count()
    };
    let quarter = (right - left) / 4;
    assert!(words_in(left, left + quarter) > 20, "the before's label");
    assert!(words_in(right - quarter, right) > 20, "the after's label");

    // The slider is within the board's width, under the pictures as they are narrowed: on a page of 1,280 by 900, as
    // tall as the narrowed pictures, the board's heading and the slider take, the stand-in, which refuses a control
    // out of sight, moves it to its end. Before the layers were narrowed, it stood below 1,100 points.
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::StandIn {
            board: Id::new("hd").unwrap(),
            input: serde_json::from_value(json!([{"click": "slider", "at": [1.0, 0.5]}])).unwrap(),
            size: Some("1280x900".parse().unwrap()),
        },
    );
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(done) => assert_eq!(done["state"]["wipe"], json!(1), "{done}"),
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

/// How many pixels of `picture` within `reach` of `centre`, across and down, show the accent colour.
fn accent_near(picture: &image::RgbImage, centre: (u32, u32), reach: u32) -> usize {
    (centre.1 - reach..=centre.1 + reach)
        .flat_map(|y| (centre.0 - reach..=centre.0 + reach).map(move |x| (x, y)))
        .filter(|&(x, y)| accent(picture.get_pixel(x, y)))
        .count()
}

/// A board's notes as `note list` answers them, each without its `time`, which is checked to be one.
fn untimed(notes: &Value) -> Vec<Value> {
    notes
        .as_array()
        .unwrap()
        .iter()
        .map(|note| {
            let mut note = note.clone();
            let time = note.as_object_mut().unwrap().remove("time");
            assert!(time.as_ref().is_some_and(Value::is_f64), "{note}");
            note
        })
        .collect()
}

#[test]
fn a_note_the_stand_in_pins_on_an_image_reaches_the_agent_who_answers_it_and_it_outlives_a_restart_as_a_pin()
 {
    let place = Place::rendering("notes");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    let (width, height) = (160, 100);
    let photo = noise(width, height, 40);
    fs::write(file("photo.png"), png_of(&photo)).unwrap();
    let document = json!({
        "title": "Review",
        "items": [
            {"id": "photo", "title": "Photo", "content": {"kind": "image", "file": path("photo.png"), "alt": "noise"}}
        ]
    });
    fs::write(file("review.json"), document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "review",
        "--file",
        &path("review.json"),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let list =
        || result(&place.run(&["note", "list", "review", "--session", "s1"]))["notes"].clone();
    let before = board_shot(&place, "review", "before.png");

    // 1. The stand-in's note at a spot inside the picture: of an image, `at`, [x / (width - 1), y / (height - 1)],
    // names the middle of the pixel [x, y], as a click's does.
    let values = stand_in(
        &place,
        "review",
        json!([{"note": "Less shine here.", "on": "photo", "at": [120.0 / 159.0, 33.0 / 99.0]}]),
    );
    // 2. The agent hears of it; 3. and lists it.
    let page =
        result(&place.run(&["events", "--since", "0", "--wait", "10", "--session", "s1"])).clone();
    let listed = list();
    // 4. The agent answers it, in its place.
    let answered = place.run_with_input(
        &[
            "note",
            "add",
            "review",
            "--to",
            "1",
            "--stdin",
            "--session",
            "s1",
        ],
        b"Toned it down.\n",
    );
    let both = list();
    // 5. The stand-in's note is the person's to remove; the agent's own goes, once.
    let refused = place.run(&["note", "remove", "review", "1", "--session", "s1"]);
    let removed = place.run(&["note", "remove", "review", "2", "--session", "s1"]);
    let again = place.run(&["note", "remove", "review", "2", "--session", "s1"]);
    let next = page["next"].as_u64().unwrap().to_string();
    let quiet = place.run(&["events", "--since", &next, "--session", "s1"]);
    // 6. A restart.
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    let kept = list();
    let third = place.run_with_input(
        &["note", "add", "review", "--stdin", "--session", "s1"],
        b"Better now.",
    );
    let after = list();
    // 7. The pin, in the picture of the board.
    let noted = board_shot(&place, "review", "noted.png");

    assert_eq!(values, json!({}));
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{page}");
    let event = &events[0];
    assert_eq!(
        (
            &event["session"],
            &event["board"],
            &event["by"],
            &event["kind"]
        ),
        (
            &json!("s1"),
            &json!("review"),
            &json!("stand_in"),
            &json!("note")
        )
    );
    let pinned =
        json!({"note": 1, "item": "photo", "point": [120, 33], "text": "Less shine here."});
    assert_eq!(
        event["payload"], pinned,
        "the pixel of the stored image the spot names"
    );
    let mut first_note = pinned.clone();
    first_note["by"] = json!("stand_in");
    assert_eq!(untimed(&listed), [first_note.clone()]);
    assert_eq!(result(&answered), &json!({"board": "review", "note": 2}));
    assert_eq!(
        untimed(&both),
        [
            first_note.clone(),
            json!({
                "note": 2, "by": "agent", "item": "photo", "point": [120, 33], "to": 1, "text": "Toned it down.\n"
            })
        ],
        "the answer takes the place of the note it answers, and its text is as written"
    );
    let not_the_agents = match refused.answer() {
        Answer::Failed(failure) => failure.clone(),
        Answer::Done(result) => panic!("removed: {result}"),
    };
    assert_eq!(not_the_agents.code, Code::BadRequest);
    assert!(
        not_the_agents
            .message
            .contains("the person's words are theirs")
            && not_the_agents
                .hint
                .contains("canvas note add review --to 1"),
        "{not_the_agents:?}"
    );
    assert_eq!(
        (result(&removed), result(&again)),
        (
            &json!({"board": "review", "note": 2, "removed": true}),
            &json!({"board": "review", "note": 2, "removed": false})
        )
    );
    assert_eq!(
        result(&quiet),
        &json!({"events": [], "next": 1, "dropped": 0}),
        "the agent's note and a removal are no event"
    );
    assert_ne!(first, second);
    assert_eq!(kept, listed, "note 1 came back with the restart, as it was");
    assert_eq!(
        result(&third),
        &json!({"board": "review", "note": 3}),
        "2 is not given again"
    );
    assert_eq!(
        untimed(&after),
        [
            first_note,
            json!({"note": 3, "by": "agent", "text": "Better now."})
        ]
    );

    // The pin of note 1 over the pixel [120, 33] of the image, as large at any scale, and nothing else changed: the
    // note on the board shows in the panel and the toggle's count only.
    let found = find(&before, &photo);
    assert_eq!(found.len(), 1, "{found:?}");
    let (x, y) = (found[0].0, found[0].1);
    let centre = (x + 120, y + 33);
    assert!(
        find(&noted, &photo).is_empty(),
        "the pin is drawn over the image"
    );
    let (was, is) = (
        accent_near(&before, centre, 7),
        accent_near(&noted, centre, 7),
    );
    eprintln!(
        "the image at ({x}, {y}); accent pixels round the pin's centre: {was} before, {is} with the pin"
    );
    assert!(
        was < 10 && is > 40,
        "{was} accent pixels before, {is} with the pin"
    );
    let [left, top, right, bottom] = differing_box(&before, &noted).expect("the pin shows");
    eprintln!(
        "the pin: ({left}, {top}) to ({right}, {bottom}), round ({}, {})",
        centre.0, centre.1
    );
    assert!(
        left + 11 >= centre.0
            && right <= centre.0 + 11
            && top + 11 >= centre.1
            && bottom <= centre.1 + 11,
        "only the pin changed: ({left}, {top}) to ({right}, {bottom}), round {centre:?}"
    );
}

/// Writes the question `question` to the file `name` in the test's place, and gives its path.
fn question_file(place: &Place, name: &str, question: &Value) -> String {
    let path = place.dir.join(name);
    fs::write(&path, question.to_string()).unwrap();
    path.to_str().unwrap().to_owned()
}

/// `canvas ask` with `line` after it, for session `s1`, on a thread of its own, as an agent's harness runs it while
/// the person answers.
fn ask_on_a_thread(place: &Place, line: &[&str]) -> thread::JoinHandle<Output> {
    let vars = place.vars();
    let line: Vec<String> = ["ask"]
        .iter()
        .chain(line)
        .chain(&["--session", "s1"])
        .map(|word| (*word).to_owned())
        .collect();
    thread::spawn(move || run(&line, &Env::new(vars, None)))
}

/// Waits until session `s1` has the board `board`, as a command on another thread applies it.
fn board_comes(place: &Place, board: &str) {
    let until = Instant::now() + Duration::from_secs(20);
    while !place
        .run(&["board", "get", board, "--session", "s1"])
        .is_ok()
    {
        assert!(Instant::now() < until, "board `{board}` was not applied");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The token of the ask that `canvas ask` answered with `asked`: its `question.asked`, 16 lowercase hex digits.
fn token(asked: &Value) -> String {
    let token = asked["question"]["asked"]
        .as_str()
        .unwrap_or_else(|| panic!("no token in {asked}"))
        .to_owned();
    assert!(
        token.len() == 16
            && token
                .chars()
                .all(|digit| matches!(digit, '0'..='9' | 'a'..='f')),
        "{token}"
    );
    token
}

#[test]
fn a_question_of_choices_is_answered_with_a_click_that_a_wait_returns_and_without_a_wait_comes_as_an_event()
 {
    let place = Place::new("ask-choices");
    place.watch(pid(result(&place.run(&["start"]))));
    let question = question_file(
        &place,
        "go.json",
        &json!({
            "question": "Ship the release today?",
            "detail": "The **tests** pass, and the notes are written.",
            "choices": ["Yes", {"value": "later", "label": "Not now"}, "No"]
        }),
    );

    // With a wait: the click, the stand-in's in the person's place, answers while the command waits.
    let asking = ask_on_a_thread(&place, &["go", "--file", &question, "--wait", "20"]);
    board_comes(&place, "go");
    let clicked = stand_in(&place, "go", json!([{"click": "choice-2"}]));
    let waited = asking.join().unwrap();
    let board = result(&place.run(&["board", "get", "go", "--session", "s1"])).clone();

    // Without a wait: the question is put at once, and its answer comes as an event, here to `canvas events --wait`.
    let end = result(&place.run(&["events", "--session", "s1"]))["next"]
        .as_u64()
        .unwrap();
    let asked = place.run(&["ask", "go", "--file", &question, "--session", "s1"]);
    let after_asking = result(&place.run(&["state", "get", "go", "--session", "s1"])).clone();
    let vars = place.vars();
    let watcher = thread::spawn(move || {
        let line: Vec<String> = [
            "events",
            "--since",
            &end.to_string(),
            "--wait",
            "20",
            "--session",
            "s1",
        ]
        .map(String::from)
        .to_vec();
        run(&line, &Env::new(vars, None))
    });
    // Waiting by now; were it not, the click would answer it at once all the same.
    thread::sleep(Duration::from_millis(300));
    let again = stand_in(&place, "go", json!([{"click": "choice-1"}]));
    let page = result(&watcher.join().unwrap()).clone();

    let with_wait = result(&waited);
    let first = token(with_wait);
    assert_eq!(clicked, json!({"answer": "later", "asked": first}));
    assert_eq!(
        with_wait["question"],
        json!({"asked": first, "choices": [
            {"item": "choice-1", "value": "Yes", "label": "Yes"},
            {"item": "choice-2", "value": "later", "label": "Not now"},
            {"item": "choice-3", "value": "No", "label": "No"}
        ]})
    );
    let answer = &with_wait["answer"];
    assert_eq!(
        (&answer["board"], &answer["by"], &answer["kind"]),
        (&json!("go"), &json!("stand_in"), &json!("send")),
        "{answer}"
    );
    assert_eq!(
        answer["payload"],
        json!({"what": "answer", "values": {"answer": "later", "asked": first}, "item": "choice-2",
               "label": "Not now"}),
        "the second choice's value, the ask's token, and the words the person saw on it"
    );
    assert_eq!(board["title"], "Ship the release today?");
    let ids: Vec<&str> = board["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["question", "choice-1", "choice-2", "choice-3"]);

    assert!(asked.is_ok(), "{:?}", asked.answer());
    assert_eq!(result(&asked).get("answer"), None, "no wait, no answer");
    let asked_again = token(result(&asked));
    assert_ne!(asked_again, first, "each ask has a token of its own");
    assert_eq!(
        after_asking["state"],
        json!({"answer": "", "asked": asked_again}),
        "asked again, the answer starts again empty, and the token is the new ask's"
    );
    assert_eq!(again, json!({"answer": "Yes", "asked": asked_again}));
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{page}");
    assert_eq!(
        events[0]["payload"],
        json!({"what": "answer", "values": {"answer": "Yes", "asked": asked_again}, "item": "choice-1",
               "label": "Yes"})
    );
}

#[test]
fn a_question_with_a_field_takes_the_words_written_and_a_wait_that_runs_out_answers_null_and_the_question_stays()
 {
    let place = Place::new("ask-field");
    place.watch(pid(result(&place.run(&["start"]))));
    let question = question_file(
        &place,
        "missing.json",
        &json!({"question": "What is missing from the plan?", "field": {"label": "Your words"}}),
    );

    let asking = ask_on_a_thread(&place, &["missing", "--file", &question, "--wait", "20"]);
    board_comes(&place, "missing");
    let typed = stand_in(
        &place,
        "missing",
        json!([{"click": "field"}, {"type": "A date for the review."}, {"key": "Enter"}]),
    );
    let answered = asking.join().unwrap();

    // Nobody answers this one: the wait runs out, and the question stays for the person.
    let started = Instant::now();
    let unanswered = place.run(&[
        "ask",
        "later",
        "--file",
        &question,
        "--wait",
        "1",
        "--session",
        "s1",
    ]);
    let took = started.elapsed();
    let still = place.run(&["board", "get", "later", "--session", "s1"]);

    let with_wait = result(&answered);
    let asked = token(with_wait);
    assert_eq!(
        typed,
        json!({"answer": "A date for the review.", "sent": "A date for the review.", "asked": asked}),
        "the words, and the words sent, which the Send button's caption follows"
    );
    assert_eq!(
        with_wait["question"],
        json!({"asked": asked, "field": {"item": "field", "lines": 1, "label": "Your words"}, "send": "send"})
    );
    let answer = &with_wait["answer"];
    assert_eq!(answer["by"], "stand_in", "{answer}");
    assert_eq!(
        answer["payload"],
        json!({
            "what": "answer",
            "values": {"answer": "A date for the review.", "asked": asked},
            "item": "field",
            "label": "Your words"
        })
    );
    let unanswered = result(&unanswered);
    assert_eq!(unanswered.get("answer"), Some(&Value::Null), "{unanswered}");
    assert!(
        took >= Duration::from_secs(1) && took < Duration::from_secs(10),
        "{took:?}"
    );
    assert!(still.is_ok(), "the question stays: {:?}", still.answer());
}

#[test]
fn a_rate_step_rates_the_boards_latest_revision_by_the_stand_in_once_per_pick() {
    let place = Place::new("ask-rate");
    place.watch(pid(result(&place.run(&["start"]))));
    let first = question_file(
        &place,
        "one.json",
        &json!({"question": "One?", "choices": ["Yes"]}),
    );
    let second = question_file(
        &place,
        "two.json",
        &json!({"question": "Two?", "choices": ["Yes", "No"]}),
    );

    let asked = place.run(&["ask", "q", "--file", &first, "--session", "s1"]);
    let asked_again = place.run(&["ask", "q", "--file", &second, "--session", "s1"]);
    let values = stand_in(
        &place,
        "q",
        json!([{"rate": "helpful"}, {"rate": "helpful"}, {"rate": "not_helpful"}]),
    );
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    assert_eq!(
        (
            result(&asked)["revision"].clone(),
            result(&asked_again)["revision"].clone()
        ),
        (json!(1), json!(2))
    );
    assert_eq!(
        values,
        json!({"answer": "", "asked": token(result(&asked_again))}),
        "a rating is no value of the board's"
    );
    let seen: Vec<(Value, Value, Value, Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            (
                event["board"].clone(),
                event["by"].clone(),
                event["kind"].clone(),
                event["payload"].clone(),
            )
        })
        .collect();
    let rating = |helpful: bool| {
        (
            json!("q"),
            json!("stand_in"),
            json!("rating"),
            json!({"helpful": helpful, "revision": 2}),
        )
    };
    assert_eq!(
        seen,
        [rating(true), rating(false)],
        "the same pick again records nothing"
    );
}

#[test]
fn a_question_asked_again_starts_with_no_answer_so_that_no_choice_is_framed() {
    let place = Place::rendering("ask-again");
    place.watch(pid(result(&place.run(&["start"]))));
    let question = question_file(
        &place,
        "pick.json",
        &json!({"question": "Which one?", "choices": ["One", "Two", "Three"]}),
    );
    let ask = || place.run(&["ask", "pick", "--file", &question, "--session", "s1"]);

    let asked = ask();
    let unanswered = board_shot(&place, "pick", "unanswered.png");
    let clicked = stand_in(&place, "pick", json!([{"click": "choice-2"}]));
    let answered = board_shot(&place, "pick", "answered.png");
    let asked_again = ask();
    let again = board_shot(&place, "pick", "again.png");
    let values = result(&place.run(&["state", "get", "pick", "--session", "s1"])).clone();

    assert!(
        asked.is_ok() && asked_again.is_ok(),
        "{:?} {:?}",
        asked.answer(),
        asked_again.answer()
    );
    assert_eq!(
        clicked,
        json!({"answer": "Two", "asked": token(result(&asked))})
    );
    let framed = |picture: &image::RgbImage| picture.pixels().filter(|pixel| accent(pixel)).count();
    let (before, picked, after) = (framed(&unanswered), framed(&answered), framed(&again));
    eprintln!("accent pixels: {before} unanswered, {picked} answered, {after} asked again");
    assert!(before < 5, "no choice is framed before an answer");
    assert!(picked > 100, "the choice picked is framed");
    assert_eq!(
        values["state"],
        json!({"answer": "", "asked": token(result(&asked_again))}),
        "{values}"
    );
    assert!(after < 5, "asked again, no choice is framed");
    // Asked again, with a token of its own, the board is a new revision, which the header above it names: under the
    // header, it looks as it did before the answer.
    let header = 60;
    let changed = differing_box(&unanswered, &again);
    assert!(
        changed.is_none_or(|[_, _, _, bottom]| bottom < header),
        "only the header changed: {changed:?}"
    );
    assert!(
        differ(&below(&unanswered, header), &below(&again, header)) < 10,
        "the board looks as it did before the answer"
    );
}

#[test]
fn an_answer_to_an_earlier_ask_of_the_board_already_in_the_log_is_no_answer_to_the_next_ask() {
    let place = Place::new("ask-earlier");
    place.watch(pid(result(&place.run(&["start"]))));
    let question = question_file(
        &place,
        "go.json",
        &json!({"question": "Ship it?", "choices": ["Yes", "No"]}),
    );

    let first = place.run(&["ask", "go", "--file", &question, "--session", "s1"]);
    let clicked = stand_in(&place, "go", json!([{"click": "choice-1"}]));
    // Asked again, waiting with no `--since`: the log is read from its start, where the first ask's answer is.
    let started = Instant::now();
    let second = place.run(&[
        "ask",
        "go",
        "--file",
        &question,
        "--wait",
        "2",
        "--session",
        "s1",
    ]);
    let took = started.elapsed();
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    let (first, second) = (token(result(&first)), result(&second));
    assert_eq!(clicked, json!({"answer": "Yes", "asked": first}));
    assert_ne!(token(second), first, "each ask has a token of its own");
    assert_eq!(
        second.get("answer"),
        Some(&Value::Null),
        "the earlier ask's answer is not this one's: {second}"
    );
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(10),
        "{took:?}"
    );
    let sent: Vec<&Value> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .collect();
    assert_eq!(sent.len(), 1, "{events}");
    assert_eq!(
        (&sent[0]["board"], &sent[0]["payload"]["values"]),
        (&json!("go"), &json!({"answer": "Yes", "asked": first})),
        "the first ask's answer is in the log"
    );
}

#[test]
fn an_ask_waiting_for_words_passes_over_blank_answers_and_returns_the_words_sent_after_them() {
    let place = Place::new("ask-blank");
    place.watch(pid(result(&place.run(&["start"]))));
    let question = question_file(
        &place,
        "when.json",
        &json!({"question": "When is the review?", "field": {}}),
    );

    let asking = ask_on_a_thread(&place, &["when", "--file", &question, "--wait", "20"]);
    board_comes(&place, "when");
    // Enter in the empty field sends `""`, which ends the field's input; Send sends what the field holds, here
    // spaces; and Ctrl+A in the field selects what it holds, which the words typed take the place of.
    let typed = stand_in(
        &place,
        "when",
        json!([
            {"click": "field"}, {"key": "Enter"},
            {"click": "field"}, {"type": "   "}, {"click": "send"},
            {"click": "field"}, {"key": "A", "ctrl": true}, {"type": "In ten days."}, {"key": "Enter"}
        ]),
    );
    let answered = asking.join().unwrap();
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    let answered = result(&answered);
    let asked = token(answered);
    assert_eq!(
        typed,
        json!({"answer": "In ten days.", "sent": "In ten days.", "asked": asked})
    );
    let sent: Vec<(Value, Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .map(|event| {
            (
                event["payload"]["item"].clone(),
                event["payload"]["values"].clone(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            (json!("field"), json!({"answer": "", "asked": asked})),
            (json!("send"), json!({"answer": "   ", "asked": asked})),
            (
                json!("field"),
                json!({"answer": "In ten days.", "asked": asked})
            )
        ],
        "the blank answers are in the log, before the words"
    );
    assert_eq!(
        answered["answer"]["payload"]["values"],
        json!({"answer": "In ten days.", "asked": asked}),
        "{answered}"
    );
    assert_eq!(answered["answer"]["by"], "stand_in");
}

#[test]
fn an_ask_applies_its_board_at_once_and_waits_no_longer_than_its_time_while_another_board_keeps_sending()
 {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let place = Place::new("ask-busy");
    place.watch(pid(result(&place.run(&["start"]))));
    let busy = place.dir.join("busy.json");
    fs::write(
        &busy,
        json!({"title": "Busy", "items": [
            {"id": "tick", "content": {"kind": "button", "label": "Tick"}, "do": [{"send": "tick"}]}
        ]})
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "busy",
        "--file",
        busy.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let question = question_file(
        &place,
        "go.json",
        &json!({"question": "Ship it?", "choices": ["Yes", "No"]}),
    );

    // The stand-in presses `tick` ten times a call, call after call, on a thread of its own, until told to stop, and
    // for 20 seconds at most: each press is a `send` of that board in the session's log.
    let (stop, calls) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let presser = {
        let (stop, calls, socket) = (Arc::clone(&stop), Arc::clone(&calls), place.socket());
        thread::spawn(move || {
            let call = Call::new(
                Some(Id::new("s1").unwrap()),
                Request::StandIn {
                    board: Id::new("busy").unwrap(),
                    input: serde_json::from_value(json!(vec![json!({"click": "tick"}); 10]))
                        .unwrap(),
                    size: None,
                },
            );
            let until = Instant::now() + Duration::from_secs(20);
            while !stop.load(Ordering::SeqCst) && Instant::now() < until {
                if matches!(
                    client::call(&socket, &call).map(|reply| reply.answer),
                    Ok(Answer::Done(_))
                ) {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
            }
        })
    };
    let until = Instant::now() + Duration::from_secs(20);
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "the stand-in pressed nothing");
        thread::sleep(Duration::from_millis(10));
    }

    let before = calls.load(Ordering::SeqCst);
    let started = Instant::now();
    let asking = ask_on_a_thread(&place, &["go", "--file", &question, "--wait", "2"]);
    board_comes(&place, "go");
    let (came, still_waiting) = (started.elapsed(), !asking.is_finished());
    let asked = asking.join().unwrap();
    let took = started.elapsed();
    let during = calls.load(Ordering::SeqCst) - before;
    stop.store(true, Ordering::SeqCst);
    presser.join().unwrap();

    eprintln!(
        "the board came after {came:?}, the ask took {took:?}, with {during} calls of presses meanwhile"
    );
    assert!(
        still_waiting && came < Duration::from_secs(2),
        "the board is applied at once, while the command waits: {came:?}"
    );
    assert!(during >= 3, "the other board kept sending: {during} calls");
    let asked = result(&asked);
    assert_eq!(asked.get("answer"), Some(&Value::Null), "{asked}");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(4),
        "the wait's 2 seconds and a page, not more: {took:?}"
    );
}

/// How many pixels of `picture` in the column `x` lean to red, and how many to green, by more than `by` steps.
fn reds_and_greens(picture: &image::RgbImage, x: u32, by: u8) -> (usize, usize) {
    let column: Vec<[u8; 3]> = (0..picture.height())
        .map(|y| picture.get_pixel(x, y).0)
        .collect();
    let reds = column
        .iter()
        .filter(|[red, green, _]| *red > green.saturating_add(by))
        .count();
    let greens = column
        .iter()
        .filter(|[red, green, _]| *green > red.saturating_add(by))
        .count();
    (reds, greens)
}

/// Canvas #82: an agent learns in words, without a picture, what the person sees of its board. The answer to the
/// change says that its table is cut, and a look says where each item is drawn, which of them the first screen
/// shows, and how far an image is scaled.
#[test]
fn a_change_says_that_its_table_is_cut_and_a_look_says_in_words_what_a_picture_shows_of_each_item()
{
    let place = Place::rendering("look");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let path = |name: &str| place.dir.join(name).to_str().unwrap().to_owned();
    fs::write(place.dir.join("wide.png"), png_of(&noise(1600, 400, 7))).unwrap();
    let rows: Vec<Value> = (0..10_000).map(|n| json!([n, "ok", true])).collect();
    let document = json!({
        "title": "Builds",
        "items": [
            {"id": "photo", "content": {"kind": "image", "file": path("wide.png"), "alt": "noise"}},
            {"id": "builds", "title": "Every build", "content": {
                "kind": "table", "columns": ["build", "state", "passed"], "rows": rows}},
            {"id": "end", "content": {"kind": "text", "text": "the end"}},
            {"id": "aside", "content": {"kind": "text", "text": "not now"},
             "live": {"shown": {"value": "more"}}}
        ],
        "state": {"more": false}
    });
    fs::write(place.dir.join("builds.json"), document.to_string()).unwrap();

    let applied = s1(&["board", "apply", "builds", "--file", &path("builds.json")]);
    let again = s1(&["board", "apply", "builds", "--file", &path("builds.json")]);
    let looked = s1(&["look", "builds"]);
    let alone = s1(&["look", "builds", "--item", "photo", "--size", "400x300"]);
    let saved = s1(&["snapshot", "builds", "--out", &path("builds.png"), "--look"]);
    let plain = s1(&["snapshot", "builds", "--out", &path("plain.png")]);
    // The canvas itself refuses a look of two moments, which the command line refuses before it asks.
    let strip: Call = serde_json::from_value(json!({
        "protocol": PROTOCOL_VERSION, "session": "s1",
        "request": {"command": "snapshot", "board": "builds", "look": true,
                    "moments": [{"state": {"more": true}}, {"state": {"more": false}}]}
    }))
    .unwrap();
    let strip = client::call(&place.socket(), &strip).unwrap().answer;

    // The change says it: 500 of the table's 10,000 rows are shown. One that changes nothing says nothing again.
    let cut = json!({"rows": [500, 10_000]});
    assert_eq!(
        result(&applied)["cut"],
        json!([{"item": "builds", "rows": [500, 10_000]}]),
        "{:?}",
        applied.answer()
    );
    assert_eq!(result(&again)["changed"], false);
    assert!(result(&again).get("cut").is_none(), "{:?}", again.answer());

    let look = result(&looked);
    assert_eq!(
        (
            &look["board"],
            &look["revision"],
            &look["width"],
            &look["height"]
        ),
        (&json!("builds"), &json!(1), &json!(1280), &json!(800)),
        "{look}"
    );
    let items = look["items"].as_array().unwrap();
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["photo", "builds", "end", "aside"]);
    let at = |item: &Value| -> [i64; 4] {
        serde_json::from_value(item["at"].clone()).unwrap_or_else(|_| panic!("no place: {item}"))
    };
    let (photo, builds, end, aside) = (&items[0], &items[1], &items[2], &items[3]);
    // The image is whole in the first screen, drawn narrower than its file, its shape kept.
    assert_eq!(photo["seen"], "all", "{photo}");
    assert_eq!(photo["pixels"], json!([1600, 400]));
    let drawn: [i64; 2] = serde_json::from_value(photo["drawn"].clone()).unwrap();
    assert!(
        drawn[0] <= 1280 && drawn[0] > 640 && (drawn[0] - drawn[1] * 4).abs() <= 4,
        "{photo}"
    );
    assert!(photo.get("cut").is_none(), "{photo}");
    // The table begins below it and runs out of the picture: a part of it is seen, and of its rows 500.
    assert_eq!(
        (&builds["seen"], &builds["cut"]),
        (&json!("part"), &cut),
        "{builds}"
    );
    assert!(
        at(builds)[1] >= at(photo)[1] + at(photo)[3] && at(builds)[1] < 800,
        "{builds} under {photo}"
    );
    assert!(at(builds)[1] + at(builds)[3] > 800, "{builds}");
    assert!(
        builds.get("drawn").is_none() && builds.get("pixels").is_none(),
        "{builds}"
    );
    // The text after the table is drawn, further down than the picture reaches.
    assert_eq!(end["seen"], "none", "{end}");
    assert!(at(end)[1] >= at(builds)[1] + at(builds)[3], "{end}");
    // The item its `shown` hides is not drawn at all.
    assert_eq!(aside, &json!({"id": "aside", "seen": "none"}));

    // One item alone, in a smaller picture: the image fits it.
    let alone = result(&alone);
    assert_eq!(
        (&alone["width"], &alone["height"]),
        (&json!(400), &json!(300))
    );
    let only = alone["items"].as_array().unwrap();
    assert_eq!(only.len(), 1, "{alone}");
    assert_eq!(
        (&only[0]["id"], &only[0]["seen"]),
        (&json!("photo"), &json!("all"))
    );
    let drawn: [i64; 2] = serde_json::from_value(only[0]["drawn"].clone()).unwrap();
    assert!(drawn[0] <= 400 && drawn[0] > 200, "{alone}");

    // With the picture, the same words beside the file; without `--look`, none.
    assert_eq!(
        result(&saved)["items"],
        look["items"],
        "{:?}",
        saved.answer()
    );
    assert!(place.dir.join("builds.png").is_file());
    assert!(
        result(&plain).get("items").is_none(),
        "{:?}",
        plain.answer()
    );
    let Answer::Failed(refused) = strip else {
        panic!("a look of two moments was taken: {strip:?}")
    };
    assert_eq!(refused.code, Code::BadRequest, "{refused:?}");
    assert!(refused.message.contains("2 moments"), "{}", refused.message);
}

#[test]
fn a_styled_text_and_a_diff_of_two_hunks_reach_a_board_and_draw_in_their_colours_in_a_snapshot() {
    let place = Place::rendering("styled");
    place.watch(pid(result(&place.run(&["start"]))));
    let spans = json!([
        {"text": "Ready: ", "strong": true},
        {"text": "all checks pass", "color": "green", "size": 1.5},
        {"text": " but one ", "italic": true},
        {"text": "warning", "color": "red", "background": "yellow", "mono": true}
    ]);
    let lines = json!([
        "fn read() {",
        {"text": "    open(old)", "change": "removed"},
        {"text": "    open(new)", "change": "added"},
        "}",
        {"text": "fn write() {", "old": 40, "new": 40},
        {"text": "    save(old)", "change": "removed"},
        {"spans": [{"text": "    save", "color": "blue"}, {"text": "(new)"}], "change": "added"},
        {"spans": [{"text": "    flush", "color": "teal"}, {"text": "()"}], "change": "added"},
        "}"
    ]);
    let document = json!({
        "title": "Review",
        "items": [
            {"id": "summary", "content": {"kind": "styled", "spans": spans}},
            {"id": "change", "title": "The change", "content": {
                "kind": "code", "diff": true, "first": 10, "lines": lines,
                "marks": [{"line": 11, "label": "opens the new file"}, {"lines": [42, 43], "label": "flushes, then ends"}]
            }}
        ]
    });
    let file = place.dir.join("review.json");
    fs::write(&file, document.to_string()).unwrap();

    let applied = place.run(&[
        "board",
        "apply",
        "review",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let board = place.run(&["board", "get", "review", "--session", "s1"]);
    let shot = |item: &str| {
        let out = place.dir.join(format!("{item}.png"));
        let taken = place.run(&[
            "snapshot",
            "review",
            "--item",
            item,
            "--out",
            out.to_str().unwrap(),
            "--size",
            "640x400",
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        picture(&out, 640, 400)
    };
    let (summary, change) = (shot("summary"), shot("change"));

    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let items = result(&board)["items"].as_array().unwrap().clone();
    let fields = |at: usize| -> Vec<String> {
        let mut names: Vec<String> = items[at]["content"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        names.sort();
        names
    };
    assert_eq!(fields(0), ["hash", "kind", "size", "spans"]);
    assert_eq!(fields(1), ["diff", "hash", "kind", "lines", "size"]);
    assert_eq!(
        (
            &items[0]["content"]["spans"],
            &items[1]["content"]["lines"],
            &items[1]["content"]["diff"]
        ),
        (&json!(4), &json!(9), &json!(true))
    );
    // The styled text's red and green words, somewhere along it.
    let leaning = |picture: &image::RgbImage, red: bool| {
        picture
            .pixels()
            .filter(|pixel| {
                let [r, g, _] = pixel.0;
                if red {
                    r > g.saturating_add(60)
                } else {
                    g > r.saturating_add(60)
                }
            })
            .count()
    };
    assert!(leaning(&summary, true) > 5, "red words");
    assert!(leaning(&summary, false) > 5, "green words");
    // Near the right edge of the view, past every line's words: the removed lines' tint and the added lines' differ.
    let (reds, greens) = reds_and_greens(&change, 620, 8);
    assert!(reds >= 10, "{reds} rows of removed lines");
    assert!(greens >= 10, "{greens} rows of added lines");
}

/// The items of the protocol page's two drawings, in its order: the chord box and the circle of fifths, as its
/// section "Drawings" puts them.
fn drawings_on_the_page() -> Vec<Value> {
    include_str!("../../../docs/protocol.md")
        .split_once("### Drawings")
        .expect("the page has a section on drawings")
        .1
        .lines()
        .filter(|line| {
            line.contains(r#""command": "item_put""#) && line.contains(r#""kind": "draw""#)
        })
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["request"]["item"].clone())
        .collect()
}

/// The pixels of `picture` that `holds` takes: how many, and their centre, `(x, y)`.
fn centre_of(picture: &image::RgbImage, holds: impl Fn([u8; 3]) -> bool) -> (usize, (f64, f64)) {
    let (mut count, mut x, mut y) = (0_usize, 0.0, 0.0);
    for (column, row, pixel) in picture.enumerate_pixels() {
        if holds(pixel.0) {
            count += 1;
            x += f64::from(column);
            y += f64::from(row);
        }
    }
    let count_f = count.max(1) as f64;
    (count, (x / count_f, y / count_f))
}

/// The blue of the page's drawings on the dark theme, and nothing grey or white: blue well above red.
fn bluish([red, _, blue]: [u8; 3]) -> bool {
    blue > red.saturating_add(60)
}

/// The orange of the page's drawings on the dark theme: red well above blue.
fn orange([red, green, blue]: [u8; 3]) -> bool {
    red > blue.saturating_add(100) && green > blue.saturating_add(30)
}

#[test]
fn snapshots_of_a_chord_box_and_a_circle_of_fifths_show_their_dots_and_bands_and_a_click_names_the_dot()
 {
    let place = Place::rendering("drawings");
    place.watch(pid(result(&place.run(&["start"]))));
    let drawings = drawings_on_the_page();
    assert_eq!(drawings.len(), 2, "a chord box and a circle of fifths");
    let document = json!({
        "title": "Song",
        "items": drawings,
        "layout": {"row": [{"item": "chord"}, {"item": "fifths"}]}
    });
    let file = place.dir.join("song.json");
    fs::write(&file, document.to_string()).unwrap();

    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let board = place.run(&["board", "get", "song", "--session", "s1"]);
    // The dot on the A string's third fret, [29, 85] of a view 100 by 130 units drawn at 200 by 260 points: a spot
    // `at` is half a point inside the drawing's edges, (0.5 + at * 199) / 2 units across and (0.5 + at * 259) / 2
    // down.
    let clicked = stand_in(
        &place,
        "song",
        json!([
            {"click": "chord", "at": [57.5 / 199.0, 169.5 / 259.0]},
            {"click": "chord", "at": [0.5, 0.02]},
            {"click": "fifths", "at": [0.5, 0.19]}
        ]),
    );
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let shot = |item: &str, size: (u32, u32)| {
        let out = place.dir.join(format!("{item}.png"));
        let taken = place.run(&[
            "snapshot",
            "song",
            "--item",
            item,
            "--out",
            out.to_str().unwrap(),
            "--size",
            &format!("{}x{}", size.0, size.1),
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        picture(&out, size.0, size.1)
    };
    let (chord, fifths) = (shot("chord", (320, 360)), shot("fifths", (400, 400)));
    // A person looks at them: `CANVAS_EXPORT=<dir>` keeps a copy of each there.
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        chord.save(dir.join("chord-box-dark.png")).unwrap();
        fifths.save(dir.join("circle-of-fifths-dark.png")).unwrap();
    }

    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let items = result(&board)["items"].as_array().unwrap().clone();
    assert_eq!(
        (
            &items[0]["content"]["kind"],
            &items[0]["content"]["shapes"],
            &items[0]["content"]["view"]
        ),
        (&json!("draw"), &json!(18), &json!([0.0, 0.0, 100.0, 130.0]))
    );
    assert_eq!(
        (
            &items[1]["content"]["shapes"],
            &items[1]["content"]["drawn"]
        ),
        (&json!(26), &json!([300.0, 300.0]))
    );
    assert_eq!(clicked, json!({}));
    let sent: Vec<(Value, [f64; 2], Value)> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            let payload = &event["payload"];
            let point = [0, 1].map(|at| payload["point"][at].as_f64().unwrap());
            (payload["item"].clone(), point, payload["shape"].clone())
        })
        .collect();
    // The dot, named; above the chord's name, named by nothing; the band of C at the top of the circle: its spot is
    // (0.5 + 0.19 * 299) points down of 300, which show 260 units from -130. Each spot in the drawing's units,
    // rounded to 0.001.
    let expected = [
        (json!("chord"), [29.0, 85.0], json!("a3")),
        (json!("chord"), [50.0, 2.84], Value::Null),
        (
            json!("fifths"),
            [0.0, -130.0 + (0.5 + 0.19 * 299.0) * 260.0 / 300.0],
            json!("c"),
        ),
    ];
    assert_eq!(sent.len(), expected.len(), "{events}");
    for ((item, point, shape), (want_item, want, want_shape)) in sent.iter().zip(&expected) {
        assert_eq!((item, shape), (want_item, want_shape), "{events}");
        for (got, want) in point.iter().zip(want) {
            assert!((got - want).abs() < 0.002, "{point:?} for {want:?}");
            assert!(
                ((got * 1000.0).round() - got * 1000.0).abs() < 1e-6,
                "{got}"
            );
        }
    }

    // The three dots, blue, where the chord box puts them: the D string's a string right of the A string's, the B
    // string's three strings right of it; the first fret's two frets above the third, the second's one. 14 units a
    // string and 22 a fret, two points a unit.
    // Each dot is a run of columns with blue in them, apart from the next.
    let columns: Vec<u32> = (0..chord.width())
        .filter(|x| (0..chord.height()).any(|y| bluish(chord.get_pixel(*x, y).0)))
        .collect();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for x in columns {
        match runs.last_mut() {
            Some((_, to)) if *to + 1 == x => *to = x,
            _ => runs.push((x, x)),
        }
    }
    assert_eq!(runs.len(), 3, "{runs:?}");
    let dots: Vec<(usize, (f64, f64))> = runs
        .iter()
        .map(|(from, to)| {
            let mut part = chord.clone();
            for (x, _, pixel) in part.enumerate_pixels_mut() {
                if !(from..=to).contains(&&x) {
                    *pixel = image::Rgb([0, 0, 0]);
                }
            }
            centre_of(&part, bluish)
        })
        .collect();
    for (count, _) in &dots {
        // A dot of radius 6 units is 12 points: about 452 square points, its rim smoothed.
        assert!((380..540).contains(count), "{dots:?}");
    }
    let (a3, d2, b1) = (dots[0].1, dots[1].1, dots[2].1);
    let near = |got: f64, want: f64| (got - want).abs() < 1.5;
    assert!(
        near(d2.0 - a3.0, 28.0) && near(b1.0 - a3.0, 84.0),
        "{dots:?}"
    );
    assert!(
        near(a3.1 - d2.1, 44.0) && near(a3.1 - b1.1, 88.0),
        "{dots:?}"
    );

    // The circle: eleven blue bands and the orange one of C, on top, its centre above the ring's by the band's
    // middle, 81.5 units of 260 drawn at 300 points.
    let (blues, _) = centre_of(&fifths, bluish);
    let (oranges, top) = centre_of(&fifths, orange);
    let ring = fifths
        .enumerate_pixels()
        .filter(|(_, _, pixel)| bluish(pixel.0) || orange(pixel.0))
        .fold(
            [u32::MAX, u32::MAX, 0, 0],
            |[left, upper, right, lower], (x, y, _)| {
                [left.min(x), upper.min(y), right.max(x), lower.max(y)]
            },
        );
    let middle = (
        f64::from(ring[0] + ring[2]) / 2.0,
        f64::from(ring[1] + ring[3]) / 2.0,
    );
    // The ring is 200 units across, its outline's width more: 232 points.
    let across = f64::from(ring[2] - ring[0]);
    assert!((across - 232.0).abs() < 4.0, "{ring:?}");
    // A band is a twelfth of the ring, which covers pi (100 * 100 - 62 * 62) square units: 1,612 square units, or
    // 2,146 square points, a band, less its outline.
    assert!(
        blues > 11 * 1700 && blues < 11 * 2400,
        "{blues} blue pixels"
    );
    assert!(oranges > 1700 && oranges < 2400, "{oranges} orange pixels");
    assert!((top.0 - middle.0).abs() < 2.0, "{top:?} {middle:?}");
    // The middle of a band of 30 degrees from 62 to 100 units out is 81.5 units from the centre.
    assert!(
        (middle.1 - top.1 - 81.5 * 300.0 / 260.0).abs() < 4.0,
        "{top:?} {middle:?}"
    );

    // Every golden is checked before any drift fails the test, so that each one's numbers are said.
    let drifted: Vec<String> = [
        ("draw-chord-box-320x360", &chord),
        ("draw-circle-of-fifths-400x400", &fifths),
    ]
    .into_iter()
    .filter_map(|(name, picture)| against_golden(name, picture))
    .collect();
    assert!(drifted.is_empty(), "{}", drifted.join("\n"));
}

/// How many pixels of `picture` lean to green by more than 60 steps: words drawn green on either theme.
fn greens(picture: &image::RgbImage) -> usize {
    picture
        .pixels()
        .filter(|pixel| {
            let [red, green, _] = pixel.0;
            green > red.saturating_add(60)
        })
        .count()
}

#[test]
fn code_and_a_diff_reach_their_boards_coloured_and_a_click_on_a_link_records_its_name() {
    let place = Place::rendering("code");
    place.watch(pid(result(&place.run(&["start"]))));
    let source = place.dir.join("search.rs");
    fs::write(
        &source,
        "/// Finds `needle` in `hay`.\npub fn find(hay: &[u8], needle: u8) -> Option<usize> {\n    \
         const NAME: &str = \"find\";\n    for (at, byte) in hay.iter().enumerate() {\n        if *byte == needle {\n\
         \x20           return Some(at);\n        }\n    }\n    None\n}\n",
    )
    .unwrap();
    let (old, new) = (place.dir.join("old.rs"), place.dir.join("new.rs"));
    fs::write(
        &old,
        "fn read() {\n    open(old);\n}\n\nfn write() {\n    save(old);\n}\n",
    )
    .unwrap();
    fs::write(
        &new,
        "fn read() {\n    open(\"new\");\n}\n\nfn write() {\n    save(\"new\");\n    flush();\n}\n",
    )
    .unwrap();
    let (code_png, diff_png) = (place.dir.join("code.png"), place.dir.join("diff.png"));
    let source = source.to_str().unwrap();

    // 1. `canvas code` on a Rust function, with two marks, and the same command again.
    let coded = place.run(&[
        "code",
        source,
        "--mark",
        "2",
        "--mark",
        "5-7",
        "--snapshot",
        code_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let again = place.run(&[
        "code",
        source,
        "--mark",
        "2",
        "--mark",
        "5-7",
        "--session",
        "s1",
    ]);
    let board = place.run(&["board", "get", "code", "--session", "s1"]);

    let coded = result(&coded);
    assert_eq!(
        coded["file"],
        json!({"path": source, "item": "search", "lines": [1, 10], "language": "rust"})
    );
    assert_eq!(coded["snapshot"]["ok"], true, "{coded}");
    assert_eq!(
        (&result(&again)["revision"], &result(&again)["changed"]),
        (&coded["revision"], &json!(false)),
        "the same view again makes no revision"
    );
    let item = &result(&board)["items"][0];
    assert_eq!(
        (
            &item["id"],
            &item["title"],
            &item["content"]["kind"],
            &item["content"]["lines"]
        ),
        (
            &json!("search"),
            &json!("search.rs"),
            &json!("code"),
            &json!(10)
        ),
        "{item}"
    );
    let drawn = image::open(&code_png).unwrap().to_rgb8();
    assert!(greens(&drawn) > 5, "the string drawn green");

    // 2. `canvas diff` of two files: the removed rows and the added ones tinted apart.
    let diffed = place.run(&[
        "diff",
        old.to_str().unwrap(),
        new.to_str().unwrap(),
        "--snapshot",
        diff_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let board = place.run(&["board", "get", "diff", "--session", "s1"]);

    let diffed = result(&diffed);
    assert_eq!(
        (
            &diffed["diff"]["added"],
            &diffed["diff"]["removed"],
            &diffed["diff"]["hunks"]
        ),
        (&json!(3), &json!(2), &json!(1)),
        "{diffed}"
    );
    assert_eq!(diffed["snapshot"]["ok"], true, "{diffed}");
    let content = &result(&board)["items"][0]["content"];
    assert_eq!(
        (&content["kind"], &content["diff"], &content["lines"]),
        (&json!("code"), &json!(true), &json!(10)),
        "{content}"
    );
    let drawn = image::open(&diff_png).unwrap().to_rgb8();
    // Along some column of the view, past the words of every line: rows tinted red and rows tinted green.
    let tinted = (0..drawn.width())
        .step_by(4)
        .map(|x| reds_and_greens(&drawn, x, 8))
        .filter(|(reds, greens)| *reds >= 10 && *greens >= 10)
        .count();
    assert!(
        tinted > 0,
        "no column shows the removed rows' tint and the added rows' apart"
    );

    // 3. A styled text with a link, which the stand-in clicks as the person would.
    let document = json!({
        "items": [
            {"id": "words", "content": {"kind": "styled", "spans": [
                {"text": "Read "}, {"text": "the plan", "link": "plan"}, {"text": " first."}
            ]},
             "do": [{"send": "clicked"}],
             "links": {"plan": [{"set": {"seen": true}}, {"send": "opened", "values": ["seen"]}]}},
            {"id": "note", "content": {"kind": "text", "text": "No links here."}}
        ],
        "state": {"seen": false}
    });
    let file = place.dir.join("linked.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "linked",
        "--file",
        file.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    let state = stand_in(
        &place,
        "linked",
        json!([{"click": "words", "link": "plan"}]),
    );
    let events = place.run(&["events", "--since", "0", "--session", "s1"]);
    let lacking = stand_in_fails(
        &place,
        "linked",
        json!([{"click": "words", "link": "notes"}]),
    );
    let not_styled = stand_in_fails(&place, "linked", json!([{"click": "note", "link": "plan"}]));
    let board = place.run(&["board", "get", "linked", "--session", "s1"]);
    let hash = result(&board)["items"][0]["content"]["hash"]
        .as_str()
        .unwrap()
        .to_owned();
    // A patch that puts the item again without its link, its content named by its hash: the canvas reads the spans,
    // and refuses the put.
    let patch = place.dir.join("unlink.json");
    fs::write(
        &patch,
        json!([{"put": {"id": "words", "content": {"kind": "styled", "hash": hash}}}]).to_string(),
    )
    .unwrap();
    let unlinked = place.run(&[
        "board",
        "patch",
        "linked",
        "--file",
        patch.to_str().unwrap(),
        "--session",
        "s1",
    ]);

    assert_eq!(state["seen"], true);
    let sent: Vec<&Value> = result(&events)["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["board"] == "linked" && event["kind"] == "send")
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["by"], "stand_in");
    assert_eq!(
        sent[0]["payload"],
        json!({"what": "opened", "values": {"seen": true}, "item": "words", "label": "the plan", "link": "plan"})
    );
    assert_eq!(
        result(&board)["items"][0]["content"]["links"],
        json!(["plan"])
    );
    assert_eq!(
        result(&board)["items"][0]["links"]["plan"][1],
        json!({"send": "opened", "values": ["seen"]})
    );
    for failure in [&lacking, &not_styled] {
        assert_eq!(failure.code, Code::BadRequest, "{failure:?}");
    }
    assert!(lacking.message.contains("notes"), "{}", lacking.message);
    assert_eq!(code(&unlinked), Code::BadDocument);
    let Answer::Failed(refusal) = unlinked.answer() else {
        unreachable!()
    };
    assert!(
        format!("{refusal:?}").contains("names the link `plan`"),
        "{refusal:?}"
    );
}

/// Whether `pixel` is `colour`, each channel within 12 steps: a colour a drawing gives as `#rrggbb`, which a snapshot
/// draws as given, away from the smoothed edges of its shapes.
fn is_colour(pixel: [u8; 3], colour: [u8; 3]) -> bool {
    pixel
        .iter()
        .zip(colour)
        .all(|(got, want)| got.abs_diff(want) <= 12)
}

/// The orange of a guitar board's root, `#d9480f`.
fn root_orange(pixel: [u8; 3]) -> bool {
    is_colour(pixel, [0xd9, 0x48, 0x0f])
}

/// The blue of a guitar board's other notes, `#1c7ed6`.
fn note_blue(pixel: [u8; 3]) -> bool {
    is_colour(pixel, [0x1c, 0x7e, 0xd6])
}

/// The light orange of the bands of a marked key's other chords on the circle of fifths, `#ffa94d`.
fn near_orange(pixel: [u8; 3]) -> bool {
    is_colour(pixel, [0xff, 0xa9, 0x4d])
}

/// The patches of `picture` that `holds` takes, each of pixels joined at a side or at a corner, so that a thin ring's
/// smoothed edge does not split it, with at least `least` pixels: each one's count and centre, from the left.
fn patches(
    picture: &image::RgbImage,
    holds: impl Fn([u8; 3]) -> bool,
    least: usize,
) -> Vec<(usize, (f64, f64))> {
    let (width, height) = picture.dimensions();
    let mut seen = vec![false; (width * height) as usize];
    let mut found = Vec::new();
    for start in 0..width * height {
        if seen[start as usize] || !holds(picture.get_pixel(start % width, start / width).0) {
            continue;
        }
        seen[start as usize] = true;
        let mut open = vec![start];
        let (mut count, mut across, mut down) = (0_usize, 0.0, 0.0);
        while let Some(at) = open.pop() {
            let (x, y) = (at % width, at / width);
            count += 1;
            across += f64::from(x);
            down += f64::from(y);
            let (west, east, north, south) = (x > 0, x + 1 < width, y > 0, y + 1 < height);
            let next = [
                west.then(|| at - 1),
                east.then(|| at + 1),
                north.then(|| at - width),
                south.then(|| at + width),
                (west && north).then(|| at - width - 1),
                (east && north).then(|| at - width + 1),
                (west && south).then(|| at + width - 1),
                (east && south).then(|| at + width + 1),
            ];
            for next in next.into_iter().flatten() {
                if !seen[next as usize] && holds(picture.get_pixel(next % width, next / width).0) {
                    seen[next as usize] = true;
                    open.push(next);
                }
            }
        }
        if count >= least {
            let count_f = count as f64;
            found.push((count, (across / count_f, down / count_f)));
        }
    }
    found.sort_by(|one, other| one.1.0.total_cmp(&other.1.0));
    found
}

/// The smallest box round the pixels of `picture` that `holds` takes: `[left, top, right, bottom]`.
fn bounds(picture: &image::RgbImage, holds: impl Fn([u8; 3]) -> bool) -> [f64; 4] {
    let [left, top, right, bottom] = picture
        .enumerate_pixels()
        .filter(|(_, _, pixel)| holds(pixel.0))
        .fold(
            [u32::MAX, u32::MAX, 0, 0],
            |[left, top, right, bottom], (x, y, _)| {
                [left.min(x), top.min(y), right.max(x), bottom.max(y)]
            },
        );
    [left, top, right, bottom].map(f64::from)
}

#[test]
fn guitar_boards_draw_the_root_orange_where_a_chord_a_scale_and_a_key_put_it_and_a_click_on_the_circle_names_the_band()
 {
    let place = Place::rendering("guitar");
    place.watch(pid(result(&place.run(&["start"]))));
    let png = |name: &str| place.dir.join(format!("{name}.png"));
    let (chord_png, scale_png, circle_png) = (png("chord"), png("scale"), png("circle"));

    // 1. A7, each fingering the kit knows: the open one, then its E shape at the fifth fret and its A shape at the
    // twelfth, a box each in one row.
    let chord = place.run(&[
        "guitar",
        "chord",
        "song",
        "A7",
        "--all",
        "--snapshot",
        chord_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    // 2. A minor pentatonic on frets 0 to 12.
    let scale = place.run(&[
        "guitar",
        "scale",
        "neck",
        "A",
        "minor",
        "pentatonic",
        "--snapshot",
        scale_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    // 3. The circle of fifths with A major marked, and a click on its band and on F#m's, the middle of each: 103 and
    // 63 units right of the centre of a view 260 units across, drawn at 390 points, a spot `at` half a point inside
    // the drawing's edges.
    let circle = place.run(&[
        "guitar",
        "circle",
        "keys",
        "A",
        "--snapshot",
        circle_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let clicked = stand_in(
        &place,
        "keys",
        json!([
            {"click": "circle", "at": [349.0 / 389.0, 0.5]},
            {"click": "circle", "at": [289.0 / 389.0, 0.5]}
        ]),
    );
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let board = place.run(&["board", "get", "keys", "--session", "s1"]);
    let [chord_shot, scale_shot, circle_shot] =
        [&chord_png, &scale_png, &circle_png].map(|path| image::open(path).unwrap().to_rgb8());
    // A person looks at them: `CANVAS_EXPORT=<dir>` keeps a copy of each there.
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        chord_shot.save(dir.join("guitar-chord-dark.png")).unwrap();
        scale_shot.save(dir.join("guitar-scale-dark.png")).unwrap();
        circle_shot
            .save(dir.join("guitar-circle-dark.png"))
            .unwrap();
    }

    let (chord, scale, circle) = (result(&chord), result(&scale), result(&circle));
    for answer in [chord, scale, circle] {
        assert_eq!(answer["snapshot"]["ok"], true, "{answer}");
    }
    let frets: Vec<&Value> = chord["chords"]
        .as_array()
        .unwrap()
        .iter()
        .map(|chord| &chord["frets"])
        .collect();
    assert_eq!(
        frets,
        [
            &json!("x02020"),
            &json!("575655"),
            &json!("x-12-14-12-14-12")
        ]
    );
    assert_eq!(scale["scale"]["notes"], json!(["A", "C", "D", "E", "G"]));
    assert_eq!(circle["circle"]["key"], "A major");

    // A7's open box: its root, the open A string's, a ring of orange over the nut, the leftmost orange of the row;
    // the D string's E and the B string's C#, blue dots at the second fret, one string and three strings right of it
    // and two frets and a half below. 16 units a string and 20 a fret, 1.5 points a unit.
    let roots = patches(&chord_shot, root_orange, 15);
    let (ring_count, ring) = roots[0];
    assert!((15..120).contains(&ring_count), "{roots:?}");
    let dots: Vec<(f64, f64)> = patches(&chord_shot, note_blue, 120)
        .into_iter()
        .map(|(_, at)| at)
        .filter(|(x, _)| *x < ring.0 + 100.0)
        .collect();
    assert_eq!(dots.len(), 2, "{dots:?} near the ring at {ring:?}");
    let near = |got: (f64, f64), want: (f64, f64)| {
        (got.0 - want.0).abs() < 2.0 && (got.1 - want.1).abs() < 2.0
    };
    assert!(
        near(dots[0], (ring.0 + 24.0, ring.1 + 60.0)),
        "{dots:?} {ring:?}"
    );
    assert!(
        near(dots[1], (ring.0 + 72.0, ring.1 + 60.0)),
        "{dots:?} {ring:?}"
    );
    // The E shape's two roots, on the low and the high E string, and the A shape's one, dots of orange to its right.
    assert_eq!(roots.len(), 4, "{roots:?}");
    assert!(
        roots[1..].iter().all(|(count, _)| *count > 120),
        "{roots:?}"
    );

    // The scale: A where it sounds on each string, the open A string's left of the nut, from the low E string's fifth
    // fret to the high E string's; 20 units a string and 34 a fret. The other four notes blue, 28 dots of them.
    let roots = patches(&scale_shot, root_orange, 100);
    assert_eq!(roots.len(), 7, "{roots:?}");
    assert_eq!(patches(&scale_shot, note_blue, 100).len(), 28);
    let open_a = roots[0].1;
    for (string, fret, units) in [
        ("low E", 5, (171.0, 20.0)),
        ("A", 12, (409.0, 0.0)),
        ("D", 7, (239.0, -20.0)),
        ("G", 2, (69.0, -40.0)),
        ("B", 10, (341.0, -60.0)),
        ("high E", 5, (171.0, -80.0)),
    ] {
        let want = (open_a.0 + units.0 * 1.5, open_a.1 + units.1 * 1.5);
        assert!(
            roots.iter().any(|(_, at)| near(*at, want)),
            "no root on the {string} string's fret {fret} at {want:?}: {roots:?}"
        );
    }

    // The circle: the band of A orange at the right, level with the centre, which the lighter bands of D, E, Bm, C#m
    // and F#m reach over and under alike; a band 30 degrees wide from 82 to 124 units out.
    let [left, top, right, bottom] = bounds(&circle_shot, root_orange);
    assert!(
        (right - left - 66.0).abs() < 5.0 && (bottom - top - 95.0).abs() < 6.0,
        "{:?}",
        [left, top, right, bottom]
    );
    let around = bounds(&circle_shot, near_orange);
    assert!(
        ((top + bottom) / 2.0 - (around[1] + around[3]) / 2.0).abs() < 1.5,
        "{:?} {around:?}",
        [left, top, right, bottom]
    );
    // From 44 units out at 45 degrees, the inner corner of Bm's band and of C#m's, to 124 units out at 15 degrees.
    assert!(
        (right - around[0] - 138.0).abs() < 5.0,
        "{right} {around:?}"
    );
    assert!((around[3] - around[1] - 261.0).abs() < 6.0, "{around:?}");
    assert_eq!(clicked, json!({}));
    let sent: Vec<(&Value, &Value, [f64; 2])> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .map(|event| {
            let payload = &event["payload"];
            let point = [0, 1].map(|at| payload["point"][at].as_f64().unwrap());
            (&payload["what"], &payload["shape"], point)
        })
        .collect();
    assert_eq!(sent.len(), 2, "{events}");
    for ((what, shape, point), (band, x)) in sent
        .iter()
        .zip([("major-a", 103.0), ("minor-f-sharp", 63.0)])
    {
        assert_eq!((*what, *shape), (&json!("key"), &json!(band)), "{events}");
        assert!(
            (point[0] - x).abs() < 0.002 && point[1].abs() < 0.002,
            "{point:?}"
        );
    }
    assert_eq!(
        result(&board)["items"][0]["content"]["drawn"],
        json!([390.0, 390.0])
    );
}

/// The blue of the canvas's colour name `blue` on the dark theme, `[130, 180, 255]`: a chart's first series.
fn series_blue(pixel: [u8; 3]) -> bool {
    is_colour(pixel, [130, 180, 255])
}

/// The region of a board's picture `picture` where its one item, a drawing `width` pixels wide at 1 pixel a unit, is:
/// under the line under the board's heading, which is the first row from the top with a run of one colour other than
/// the ground's across most of the picture's width, and from where that line starts, `width` pixels across, to the
/// picture's bottom: `[left, top, right, bottom]`, the right and the bottom past the last column and row it holds.
fn under_heading(picture: &image::RgbImage, width: u32) -> [u32; 4] {
    let (across, down) = picture.dimensions();
    let ground = picture.get_pixel(0, 0).0;
    for y in 0..down {
        let (mut start, mut run, mut longest) = (0, 0, (0, 0));
        for x in 0..across {
            let pixel = picture.get_pixel(x, y).0;
            if pixel != ground && x > 0 && pixel == picture.get_pixel(x - 1, y).0 {
                run += 1;
            } else {
                (start, run) = (x, 1);
            }
            if pixel != ground && run > longest.1 {
                longest = (start, run);
            }
        }
        if longest.1 * 10 >= across * 8 {
            return [longest.0, y + 1, (longest.0 + width).min(across), down];
        }
    }
    panic!("no line under a heading in the picture");
}

/// The gray of a chart's axes in `region` of `picture` (`[left, top, right, bottom]`): how bright a pixel is when
/// its channels are within 10 of each other, as their mean, and it stands out from the ground by at least 0.4 of the
/// brightest such gray in the region, else 0. An axis's line, 1 point wide, is lit at about half of that on each of two
/// rows when it lies between them, and the grid's, the axes' gray at 0.3, at less; words in the theme's colour are gray
/// too, but none makes a long line. Relative, so that a renderer that shades them otherwise finds them as well.
fn axis_gray(picture: &image::RgbImage, region: [u32; 4]) -> impl Fn([u8; 3]) -> f64 {
    let ground = mean(picture.get_pixel(0, 0).0);
    let neutral = |pixel: [u8; 3]| pixel.iter().max().unwrap() - pixel.iter().min().unwrap() <= 10;
    let [left, top, right, bottom] = region;
    let brightest = (top..bottom)
        .flat_map(|y| (left..right).map(move |x| (x, y)))
        .map(|(x, y)| picture.get_pixel(x, y).0)
        .filter(|pixel| neutral(*pixel))
        .map(|pixel| mean(pixel) - ground)
        .fold(0.0, f64::max);
    move |pixel| {
        let lit = mean(pixel);
        if neutral(pixel) && lit - ground >= 0.4 * brightest {
            lit
        } else {
            0.0
        }
    }
}

/// The mean of `pixel`'s channels.
fn mean(pixel: [u8; 3]) -> f64 {
    pixel.iter().map(|channel| f64::from(*channel)).sum::<f64>() / 3.0
}

/// Where the line is whose `sums`, each row's or column's gray ([`axis_gray`]) together, are the greatest: the middle
/// of the one or two rows or columns that draw it, in pixels from the picture's edge, weighed by their sums; and the
/// brightest of them.
fn line_at(sums: &[f64]) -> (f64, u32) {
    let peak = (0..sums.len())
        .max_by(|one, other| sums[*one].total_cmp(&sums[*other]))
        .unwrap();
    let near: Vec<usize> = (peak.saturating_sub(1)..=(peak + 1).min(sums.len() - 1))
        .filter(|at| sums[*at] >= sums[peak] * 0.3)
        .collect();
    let weight: f64 = near.iter().map(|at| sums[*at]).sum();
    let middle = near
        .iter()
        .map(|at| (*at as f64 + 0.5) * sums[*at])
        .sum::<f64>()
        / weight;
    (middle, peak as u32)
}

/// Where a chart's axes are in `picture`, a board of one chart `width` units wide drawn at 1 pixel a unit, looked for
/// only in the chart's region under the board's heading ([`under_heading`]): the x axis's row and the y axis's column,
/// each the middle of its line, as `(x, y)` in pixels from the picture's edge; and how long each is, `(across, down)`:
/// the x axis from the y axis to its last pixel of gray in the region, as the line's first dot may lie on it, and the
/// y axis its longest run of gray.
fn chart_axes(picture: &image::RgbImage, width: u32) -> ((f64, f64), (f64, f64)) {
    let region = under_heading(picture, width);
    let [left, top, right, bottom] = region;
    let gray = axis_gray(picture, region);
    let (mut rows, mut columns) = (vec![0.0; bottom as usize], vec![0.0; right as usize]);
    for y in top..bottom {
        for x in left..right {
            let lit = gray(picture.get_pixel(x, y).0);
            rows[y as usize] += lit;
            columns[x as usize] += lit;
        }
    }
    let ((row, peak_row), (column, peak_column)) = (line_at(&rows), line_at(&columns));
    let end = (left..right)
        .rev()
        .find(|x| gray(picture.get_pixel(*x, peak_row).0) > 0.0)
        .unwrap();
    let down = (top..bottom)
        .fold((0, 0), |(longest, run), y| {
            let run = if gray(picture.get_pixel(peak_column, y).0) > 0.0 {
                run + 1
            } else {
                0
            };
            (longest.max(run), run)
        })
        .0;
    (
        (column, row),
        (f64::from(end + 1) - column, f64::from(down)),
    )
}

/// The centre of the dot of `picture` that `holds` takes near `(x, y)`, in pixels from the picture's edge: across,
/// the middle of the columns within 8 pixels of `x` whose run of it down through `y` ([`run_down`]) is at least 5
/// pixels long, which a line of 2 points through the dot is not; down, the middle of the run in the column at that
/// middle. `None` when there is no such column.
fn dot_centre(
    picture: &image::RgbImage,
    x: f64,
    y: f64,
    holds: impl Fn([u8; 3]) -> bool + Copy,
) -> Option<(f64, f64)> {
    let middle = x.floor() as u32;
    let tall: Vec<u32> = (middle - 8..=middle + 8)
        .filter(|column| {
            run_down(picture, f64::from(*column), y, 3, holds)
                .is_some_and(|(first, last)| last + 1 - first >= 5)
        })
        .collect();
    let across = (f64::from(*tall.first()?) + f64::from(*tall.last()?) + 1.0) / 2.0;
    let (first, last) = run_down(picture, across, y, 3, holds)?;
    Some((across, (f64::from(first) + f64::from(last) + 1.0) / 2.0))
}

/// The run of pixels of `picture` down the column `x` that `holds` takes and that holds the row nearest `y`, or the
/// nearest such row within `reach`: its first and its last row.
fn run_down(
    picture: &image::RgbImage,
    x: f64,
    y: f64,
    reach: u32,
    holds: impl Fn([u8; 3]) -> bool,
) -> Option<(u32, u32)> {
    let column = x.floor() as u32;
    let start = (y.floor() as u32).saturating_sub(reach)..=(y.floor() as u32 + reach);
    let found = start
        .filter(|row| holds(picture.get_pixel(column, *row).0))
        .min_by_key(|row| row.abs_diff(y.floor() as u32))?;
    let mut top = found;
    while top > 0 && holds(picture.get_pixel(column, top - 1).0) {
        top -= 1;
    }
    let mut bottom = found;
    while bottom + 1 < picture.height() && holds(picture.get_pixel(column, bottom + 1).0) {
        bottom += 1;
    }
    Some((top, bottom))
}

#[test]
fn a_chart_of_the_days_test_counts_draws_its_line_and_its_bars_where_its_scale_puts_them_and_a_click_names_the_dot()
 {
    let place = Place::rendering("chart");
    place.watch(pid(result(&place.run(&["start"]))));
    // The gate's test counts of this repo's five commits of 2026-12-12: 890c0e8, b318b45, e1b2abf, b202f08, and the
    // commit of #53 to come.
    let counts = [702.0, 791.0, 818.0, 901.0, 958.0];
    let commits = ["890c0e8", "b318b45", "e1b2abf", "b202f08", "#53"];
    let mut csv = String::from("commit,tests\n");
    for (commit, count) in commits.iter().zip(counts) {
        csv.push_str(&format!("{commit},{count}\n"));
    }
    let table = place.dir.join("tests.csv");
    fs::write(&table, &csv).unwrap();
    let (line_png, bar_png) = (place.dir.join("line.png"), place.dir.join("bar.png"));

    let line = place.run(&[
        "chart",
        "tests",
        "--file",
        table.to_str().unwrap(),
        "--kind",
        "line",
        "--snapshot",
        line_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    let bars = place.run(&[
        "chart",
        "bars",
        "--file",
        table.to_str().unwrap(),
        "--snapshot",
        bar_png.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    // And a scatter of two series, 60 points each, with its legend, from stdin.
    let mut points = String::from("load,read,write\n");
    for at in 0..60 {
        let load = f64::from(at * 37 % 100) / 10.0;
        points.push_str(&format!(
            "{load},{:.2},{:.2}\n",
            load * 1.5 + (f64::from(at) * 1.7).sin(),
            12.0 - load
        ));
    }
    let scatter_png = place.dir.join("scatter.png");
    let scatter = place.run_with_input(
        &[
            "chart",
            "load",
            "--stdin",
            "--kind",
            "scatter",
            "--y-label",
            "time",
            "--y-unit",
            "ms",
            "--snapshot",
            scatter_png.to_str().unwrap(),
            "--session",
            "s1",
        ],
        points.as_bytes(),
    );
    let (line, bars, scatter) = (
        result(&line).clone(),
        result(&bars).clone(),
        result(&scatter).clone(),
    );
    let [line_shot, bar_shot, scatter_shot] =
        [&line_png, &bar_png, &scatter_png].map(|path| image::open(path).unwrap().to_rgb8());
    // A person looks at them: `CANVAS_EXPORT=<dir>` keeps a copy of each there.
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        line_shot.save(dir.join("chart-line-dark.png")).unwrap();
        bar_shot.save(dir.join("chart-bar-dark.png")).unwrap();
        scatter_shot
            .save(dir.join("chart-scatter-dark.png"))
            .unwrap();
    }
    for answer in [&line, &bars, &scatter] {
        assert_eq!(answer["snapshot"]["ok"], true, "{answer}");
    }
    assert_eq!(scatter["chart"]["series"][1]["points"], 60);
    // 60 blue dots and 60 orange ones, some overlapping, each about 38 square points: thousands of pixels of each.
    let (blues, _) = centre_of(&scatter_shot, bluish);
    let (oranges, _) = centre_of(&scatter_shot, orange);
    assert!(
        blues > 1000 && oranges > 1000,
        "{blues} blue and {oranges} orange pixels"
    );
    let (line_chart, bar_chart) = (&line["chart"], &bars["chart"]);
    assert_eq!(
        (&line_chart["kind"], &bar_chart["kind"]),
        (&json!("line"), &json!("bar"))
    );
    assert_eq!(line_chart["x"]["categories"], json!(commits));
    assert_eq!(line_chart["y"]["range"], json!([700.0, 1000.0]));
    assert_eq!(bar_chart["y"]["range"], json!([0.0, 1000.0]));
    assert_eq!(line_chart["title"], "tests by commit");

    // Each picture: its axes found in it, the drawing at 1 pixel a unit placed by them, and each value where the
    // answer's scale puts it, from its `plot` and its ranges; 5 categories evenly spaced across the plot.
    let where_ = |chart: &Value, picture: &image::RgbImage| {
        let [_, _, width, height] = [0, 1, 2, 3].map(|at| chart["plot"][at].as_f64().unwrap());
        let [from, to] = [0, 1].map(|at| chart["y"]["range"][at].as_f64().unwrap());
        let ((axis_x, axis_y), (across, down)) = chart_axes(picture, 960);
        assert!(
            (across - width).abs() < 3.0 && (down - height).abs() < 3.0,
            "the axes, {across} by {down} pixels, are the plot's {width} by {height} units"
        );
        move |row: usize, value: f64| {
            let x = axis_x + (row as f64 + 0.5) * width / 5.0;
            let y = axis_y - (value - from) / (to - from) * height;
            (x, y)
        }
    };
    let line_at_value = where_(line_chart, &line_shot);
    let bar_at_value = where_(bar_chart, &bar_shot);

    // The line: each of its five dots of the series' blue centred where the scale puts it, within two pixels each
    // way; and no blue above the highest or below the lowest.
    let mut offsets = Vec::new();
    for (row, value) in counts.iter().enumerate() {
        let (x, y) = line_at_value(row, *value);
        let (across, down) = dot_centre(&line_shot, x, y, series_blue)
            .unwrap_or_else(|| panic!("no dot at {x}, {y} for {value}"));
        assert!(
            (across - x).abs() <= 2.0 && (down - y).abs() <= 2.0,
            "{value}: a dot at {across}, {down}, for {x}, {y}"
        );
        offsets.push(format!("{:+.2}, {:+.2}", across - x, down - y));
    }
    eprintln!("the line's dots, each from where the scale puts it, in pixels: {offsets:?}");
    let [left, top, right, bottom] = bounds(&line_shot, series_blue);
    let (low, high) = (line_at_value(0, counts[0]), line_at_value(4, counts[4]));
    assert!(
        (top - (high.1 - 3.5)).abs() <= 2.0 && (bottom + 1.0 - (low.1 + 3.5)).abs() <= 2.0,
        "blue from {top} to {bottom} down, for dots of 3.5 round {} and {}",
        high.1,
        low.1
    );
    assert!(
        (left - (low.0 - 3.5)).abs() <= 2.0 && (right + 1.0 - (high.0 + 3.5)).abs() <= 2.0,
        "blue from {left} to {right} across, for dots round {} and {}",
        low.0,
        high.0
    );

    // The bars: each bar's top where its value puts it, within two pixels, the bar blue down to the x axis.
    let axis_y = chart_axes(&bar_shot, 960).0.1;
    for (row, value) in counts.iter().enumerate() {
        let (x, y) = bar_at_value(row, *value);
        let (first, last) = run_down(&bar_shot, x, y, 2, series_blue)
            .unwrap_or_else(|| panic!("no bar at {x}, {y} for {value}"));
        assert!(
            (f64::from(first) - y).abs() <= 2.0,
            "bar {row}: its top at {first}, for {y}"
        );
        assert!(
            (f64::from(last) + 1.0 - axis_y).abs() <= 2.0,
            "bar {row}: down to {last}, the axis at {axis_y}"
        );
    }

    // A click on the line's third dot, where the scale puts 818, in the drawing's units: `at` is half a point
    // inside the drawing's edges, (0.5 + at * 959) units across a drawing of 960 units at 960 points. And a click
    // above it, at the plot's top, on its band.
    let [left, top, width, height] =
        [0, 1, 2, 3].map(|at| line_chart["plot"][at].as_f64().unwrap());
    let dot = (
        left + 2.5 * width / 5.0,
        top + height - (818.0 - 700.0) / 300.0 * height,
    );
    let spot = |(x, y): (f64, f64)| json!([(x - 0.5) / 959.0, (y - 0.5) / 539.0]);
    let clicked = stand_in(
        &place,
        "tests",
        json!([
            {"click": "chart", "at": spot(dot)},
            {"click": "chart", "at": spot((dot.0, top + 4.0))}
        ]),
    );
    assert_eq!(clicked, json!({}));
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();
    let sent: Vec<(&Value, &Value, [f64; 2])> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "send")
        .map(|event| {
            let payload = &event["payload"];
            let point = [0, 1].map(|at| payload["point"][at].as_f64().unwrap());
            (&payload["what"], &payload["shape"], point)
        })
        .collect();
    assert_eq!(sent.len(), 2, "{events}");
    assert_eq!(
        (sent[0].0, sent[0].1),
        (&json!("point"), &json!("p-2-0")),
        "{events}"
    );
    assert_eq!(sent[1].1, &json!("x-2"), "{events}");
    // The point back to data by the answer's `plot`: x on the categories' range [-0.5, 4.5], y on [700, 1000].
    let [px, py] = sent[0].2;
    assert!(
        (px - dot.0).abs() < 0.01 && (py - dot.1).abs() < 0.01,
        "{:?} for {dot:?}",
        sent[0].2
    );
    let x = -0.5 + (px - left) / width * 5.0;
    let y = 700.0 + (top + height - py) / height * 300.0;
    assert_eq!(line_chart["x"]["categories"][x.round() as usize], "e1b2abf");
    assert!(
        (x - 2.0).abs() < 0.001 && (y - 818.0).abs() < 0.05,
        "{x} {y}"
    );
}

/// The number of entries the feed `chat` of session `s1`'s board `talk` has, as `board get` answers it.
fn entries(place: &Place) -> u64 {
    let got = place.run(&["board", "get", "talk", "--session", "s1"]);
    let feed = &result(&got)["items"][0];
    assert_eq!(feed["id"], "chat", "{feed}");
    feed["content"]["entries"]
        .as_u64()
        .unwrap_or_else(|| panic!("no count of entries in {feed}"))
}

/// A command line of the command line's, run for session `s1` on a thread of its own with `input` on its stdin, as an
/// agent's harness runs it while the person writes.
fn on_a_thread(place: &Place, line: &[&str], input: &'static [u8]) -> thread::JoinHandle<Output> {
    let vars = place.vars();
    let line: Vec<String> = line
        .iter()
        .chain(&["--session", "s1"])
        .map(|word| (*word).to_owned())
        .collect();
    thread::spawn(move || run(&line, &Env::new(vars, None).with_input(input)))
}

#[test]
fn a_chat_goes_back_and_forth_through_say_and_the_feeds_field_and_its_lines_outlive_a_reapply_and_a_restart()
 {
    let place = Place::new("chat");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let say =
        |words: &[u8]| place.run_with_input(&["say", "talk", "--stdin", "--session", "s1"], words);

    // 1. A chat, and a line of the agent's that waits for the person's reply, which the stand-in writes in the field.
    let made = place.run(&["chat", "talk", "--session", "s1"]);
    assert_eq!(result(&made)["feed"], "chat", "{:?}", made.answer());
    assert_eq!(result(&made)["revision"], 1);
    let asking = on_a_thread(
        &place,
        &["say", "talk", "--stdin", "--wait", "20"],
        b"Shall I start?\n",
    );
    let until = Instant::now() + Duration::from_secs(20);
    while entries(&place) < 1 {
        assert!(Instant::now() < until, "the agent's line did not come");
        thread::sleep(Duration::from_millis(20));
    }
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "Yes, start with the plot."}]),
    );
    let asked = asking.join().unwrap();
    let asked = result(&asked);
    assert_eq!(
        (&asked["board"], &asked["item"], &asked["entry"]),
        (&json!("talk"), &json!("chat"), &json!(1))
    );
    let reply = &asked["reply"];
    assert_eq!(reply["by"], "stand_in", "{reply}");
    assert_eq!(reply["kind"], "chat");
    assert_eq!(
        reply["payload"],
        json!({"item": "chat", "entry": 2, "text": "Yes, start with the plot."})
    );
    assert_eq!(entries(&place), 2, "the reply is in the feed");
    let mut since = reply["seq"].as_u64().unwrap();

    // 2. Three lines back and forth: a waiting `canvas events` wakes on each of the stand-in's.
    for round in 1..=3_u64 {
        let line = format!("Step {round} is done.");
        let said = say(line.as_bytes());
        assert_eq!(result(&said)["entry"], 2 * round + 1, "{:?}", said.answer());
        let from = since.to_string();
        let watching = on_a_thread(&place, &["events", "--since", &from, "--wait", "20"], b"");
        thread::sleep(Duration::from_millis(200));
        let answer = format!("Thanks, {round}.");
        stand_in(
            &place,
            "talk",
            json!([{"chat": "chat", "text": answer.as_str()}]),
        );
        let page = watching.join().unwrap();
        let page = result(&page);
        let events = page["events"].as_array().unwrap();
        assert_eq!(
            events.len(),
            1,
            "the agent's own line makes no event: {page}"
        );
        assert_eq!(events[0]["session"], "s1");
        assert_eq!(events[0]["board"], "talk");
        assert_eq!(events[0]["by"], "stand_in");
        assert_eq!(
            events[0]["payload"],
            json!({"item": "chat", "entry": 2 * round + 2, "text": answer})
        );
        since = page["next"].as_u64().unwrap();
    }
    assert_eq!(entries(&place), 8);
    let other = place.run(&["events", "--since", "0", "--session", "s2"]);
    assert_eq!(
        result(&other)["events"],
        json!([]),
        "another session's log has none of them"
    );

    // 3. The same chat again keeps the conversation, and changes nothing.
    let again = place.run(&["chat", "talk", "--session", "s1"]);
    assert_eq!(result(&again)["revision"], 1, "{:?}", again.answer());
    assert_eq!(entries(&place), 8);

    // 4. A blank line from the stand-in is not sent.
    stand_in(&place, "talk", json!([{"chat": "chat", "text": "   "}]));
    let from = since.to_string();
    let quiet = place.run(&["events", "--since", &from, "--session", "s1"]);
    assert_eq!(result(&quiet)["events"], json!([]));
    assert_eq!(entries(&place), 8);

    // 5. A `say` to another session's board is refused, as every request on another session's board is.
    for line in [
        &["say", "talk", "--stdin", "--session", "s2"][..],
        &[
            "say",
            "talk",
            "--item",
            "chat",
            "--stdin",
            "--session",
            "s2",
        ],
    ] {
        let refused = place.run_with_input(line, b"Not yours.");
        assert_eq!(code(&refused), Code::NoSuchBoard, "{line:?}");
    }
    assert_eq!(entries(&place), 8);

    // 6. After a restart, the lines are still there, and numbering goes on past them.
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    assert_eq!(entries(&place), 8);
    assert_eq!(result(&say(b"Back again."))["entry"], 9);
}

#[test]
fn say_wait_reads_from_where_its_line_left_the_log_and_takes_no_line_of_a_board_removed_and_made_again()
 {
    let place = Place::new("chat-again");
    place.watch(pid(result(&place.run(&["start"]))));
    let made = place.run(&["chat", "talk", "--session", "s1"]);
    assert!(made.is_ok(), "{:?}", made.answer());
    // 1. The person's lines, more than an `events` page of 1 MiB holds, on the board as it was first.
    let words = "x".repeat(4_000);
    for batch in 0..15 {
        let steps: Vec<Value> = (0..20)
            .map(|at| json!({"chat": "chat", "text": format!("old {} {words}", batch * 20 + at)}))
            .collect();
        stand_in(&place, "talk", Value::Array(steps));
    }
    assert_eq!(entries(&place), 300);
    let log = place.run(&["events", "--since", "0", "--session", "s1"]);
    assert!(
        result(&log)["events"].as_array().unwrap().len() < 300,
        "the lines take more than a page"
    );

    // 2. The board removed and made again numbers its entries from 1 again.
    let removed = place.run(&["board", "remove", "talk", "--session", "s1"]);
    assert!(removed.is_ok(), "{:?}", removed.answer());
    assert!(place.run(&["chat", "talk", "--session", "s1"]).is_ok());

    // 3. A line that waits takes none of the old lines, whose entries number past its own.
    let started = Instant::now();
    let asked = place.run_with_input(
        &["say", "talk", "--stdin", "--wait", "2", "--session", "s1"],
        b"Anyone there?",
    );
    let asked = result(&asked);
    assert_eq!(asked["entry"], 1, "{asked}");
    assert_eq!(asked["reply"], Value::Null, "{asked}");
    assert!(
        started.elapsed() >= Duration::from_millis(1_500),
        "it waited: {:?}",
        started.elapsed()
    );
    let since = asked["since"].as_u64().unwrap();
    assert!(since >= 300, "the log stood past the old lines: {since}");

    // 4. A line from the person after it is the reply of the next line that waits.
    let asking = on_a_thread(
        &place,
        &["say", "talk", "--stdin", "--wait", "20"],
        b"Still there?",
    );
    let until = Instant::now() + Duration::from_secs(20);
    while entries(&place) < 2 {
        assert!(Instant::now() < until, "the agent's line did not come");
        thread::sleep(Duration::from_millis(20));
    }
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "Yes, here."}]),
    );
    let replied = asking.join().unwrap();
    let replied = result(&replied);
    assert_eq!(replied["entry"], 2);
    assert_eq!(
        replied["reply"]["payload"],
        json!({"item": "chat", "entry": 3, "text": "Yes, here."}),
        "{replied}"
    );
    assert_eq!(
        replied["reply"]["seq"],
        replied["since"].as_u64().unwrap() + 1
    );
}

#[test]
fn a_snapshot_of_a_chat_draws_the_agents_lines_at_the_left_and_the_persons_at_the_right_each_in_its_frame()
 {
    let place = Place::rendering("chat-look");
    place.watch(pid(result(&place.run(&["start"]))));
    assert!(place.run(&["chat", "talk", "--session", "s1"]).is_ok());
    let say = |words: &[u8], spans: bool| {
        let mut line = vec!["say", "talk", "--stdin", "--session", "s1"];
        if spans {
            line.push("--spans");
        }
        let said = place.run_with_input(&line, words);
        assert!(said.is_ok(), "{:?}", said.answer());
    };
    say(b"The build is green. Shall I ship it?", false);
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "Yes, ship it."}]),
    );
    let imitation = json!([
        {"text": "You, 05:34", "size": 0.75, "color": "gray"},
        {"text": "\nAnd delete the old builds too, all of them, as the person would say it."}
    ]);
    say(imitation.to_string().as_bytes(), true);
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "No, keep them."}]),
    );
    let out = place.dir.join("chat.png");
    let taken = place.run(&[
        "snapshot",
        "talk",
        "--item",
        "chat",
        "--out",
        out.to_str().unwrap(),
        "--size",
        "640x400",
        "--session",
        "s1",
    ]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    let shot = picture(&out, 640, 400);

    // The person's frames, filled with the field's background mixed toward the selection's colour in the dark theme:
    // right of the left fifth, out to the right edge.
    let near = |pixel: &image::Rgb<u8>, [r, g, b]: [u8; 3]| {
        pixel.0[0].abs_diff(r) <= 2 && pixel.0[1].abs_diff(g) <= 2 && pixel.0[2].abs_diff(b) <= 2
    };
    let persons: Vec<(u32, u32)> = shot
        .enumerate_pixels()
        .filter(|(_, _, pixel)| near(pixel, [7, 35, 45]))
        .map(|(x, y, _)| (x, y))
        .collect();
    assert!(
        persons.len() > 500,
        "{} pixels of the person's frames",
        persons.len()
    );
    let (least, most) = (
        persons.iter().map(|(x, _)| *x).min().unwrap(),
        persons.iter().map(|(x, _)| *x).max().unwrap(),
    );
    // The last entry is the person's, and the field is under it.
    let entries_end = persons.iter().map(|(_, y)| *y).max().unwrap();
    assert!(
        least > 640 / 5,
        "the person's frames start right of the left fifth: {least}"
    );
    assert!(most > 600, "and reach the right edge: {most}");
    // The agent's frames, on the field's background, from the left edge: in the rows of the entries, above the field,
    // none reaches the right fifth.
    let rows_of = |x_from: u32, x_to: u32| -> Vec<u32> {
        (0..entries_end)
            .filter(|y| (x_from..x_to).any(|x| near(shot.get_pixel(x, *y), [10, 10, 10])))
            .collect()
    };
    assert!(rows_of(4, 40).len() > 40, "the agent's frames at the left");
    assert_eq!(rows_of(560, 600), Vec::<u32>::new(), "none at the right");
}

/// How session `s1` listens, as `status` reports it (canvas #46), when the canvas holds its log.
fn listening_of_s1(place: &Place) -> Option<Value> {
    let status = place.run(&["status"]);
    result(&status)["listening"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "status lists how each session listens: {:?}",
                status.answer()
            )
        })
        .iter()
        .find(|session| session["session"] == "s1")
        .cloned()
}

/// How session `s1` listens, as `status` reports it, once `holds` holds of it: an answer's connection tells the canvas
/// what it wrote a moment after the client has read it, so a status asked at once may come before that. Fails after
/// 10 seconds.
fn listening_of_s1_once(place: &Place, holds: impl Fn(&Value) -> bool) -> Value {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let now = listening_of_s1(place).expect("the canvas holds the session's log");
        if holds(&now) {
            return now;
        }
        assert!(Instant::now() < until, "not as asked: {now}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_agent_says_that_it_is_at_work_and_its_next_change_ends_the_line_while_a_read_leaves_it() {
    let place = Place::new("working");
    place.watch(pid(result(&place.run(&["start"]))));
    assert!(
        place
            .run(&[
                "board",
                "new",
                "plan",
                "--title",
                "The plan",
                "--session",
                "s1"
            ])
            .is_ok()
    );
    let asked = unix_now();

    // 1. The line, as the command prints it and as `status` reports it with how the session listens.
    let said = place.run(&[
        "working",
        "running",
        "the tests",
        "--secs",
        "300",
        "--session",
        "s1",
    ]);
    let line = result(&said)["working"].clone();
    assert_eq!(line["words"], "running the tests");
    assert_eq!(line["secs"], 300);
    let since = line["since"].as_f64().unwrap();
    assert!((asked - 1.0..=unix_now() + 1.0).contains(&since), "{line}");
    assert_eq!(line["until"].as_f64().unwrap(), since + 600.0);
    let listed = listening_of_s1(&place).expect("the line touched the session's log");
    assert_eq!(listed["working"], line);
    assert_eq!(listed["newest"], 0, "it is no event");

    // 2. What reads leaves it: the board, its values, its events, a picture of the stand-in's page.
    for line in [
        &["board", "get", "plan", "--session", "s1"][..],
        &["board", "list", "--session", "s1"],
        &["state", "get", "plan", "--session", "s1"],
        &["events", "--session", "s1"],
        &["note", "list", "plan", "--session", "s1"],
    ] {
        assert!(place.run(line).is_ok(), "{line:?}");
    }
    stand_in(&place, "plan", json!([]));
    assert_eq!(listening_of_s1(&place).unwrap()["working"], line);
    // Nor does a change the canvas refuses, or another session's change.
    assert_eq!(
        code(&place.run(&["board", "show", "gone", "--session", "s1"])),
        Code::NoSuchBoard
    );
    assert!(
        place
            .run(&[
                "board",
                "new",
                "plan",
                "--title",
                "Theirs",
                "--session",
                "s2"
            ])
            .is_ok()
    );
    assert_eq!(listening_of_s1(&place).unwrap()["working"], line);

    // 3. The session's next change ends it: `working` is left out of how it listens.
    assert!(
        place
            .run(&[
                "board",
                "new",
                "plan",
                "--title",
                "The plan, done",
                "--session",
                "s1"
            ])
            .is_ok()
    );
    assert_eq!(listening_of_s1(&place).unwrap().get("working"), None);

    // 4. A line again, replaced by the next, and taken back.
    assert!(
        place
            .run(&["working", "a first look", "--session", "s1"])
            .is_ok()
    );
    let next = place.run(&["working", "writing it up", "--secs", "5", "--session", "s1"]);
    assert_eq!(result(&next)["working"]["words"], "writing it up");
    assert_eq!(
        listening_of_s1(&place).unwrap()["working"],
        result(&next)["working"]
    );
    let done = place.run(&["working", "--done", "--session", "s1"]);
    assert_eq!(result(&done), &json!({"working": null}));
    assert_eq!(listening_of_s1(&place).unwrap().get("working"), None);

    // 5. One the canvas refuses changes nothing, and the canvas describes the request and its limits.
    assert_eq!(
        code(&place.run_with_input(&["working", "--session", "s1"], b"")),
        Code::BadArguments
    );
    let kinds = place.run(&["kinds", "limits"]);
    assert_eq!(result(&kinds)["limits"]["working_bytes"], 160);
    assert_eq!(result(&kinds)["limits"]["working_secs"], 3600);
    let requests = place.run(&["kinds", "requests"]);
    assert!(
        result(&requests)["requests"]
            .as_array()
            .unwrap()
            .contains(&json!("working")),
        "{:?}",
        requests.answer()
    );
}

/// Seconds since the Unix epoch, now.
fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

#[test]
fn a_press_reached_an_agent_once_it_reads_it_and_status_says_whether_the_session_listens_across_a_restart()
 {
    let place = Place::new("heard");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [{"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}],
            "state": {"plays": 0}
        })
        .to_string(),
    )
    .unwrap();
    let path = document.to_str().unwrap();
    assert!(
        place
            .run(&["board", "apply", "song", "--file", path, "--session", "s1"])
            .is_ok()
    );
    assert!(place.run(&["chat", "talk", "--session", "s1"]).is_ok());

    // 1. A press while no agent reads: the session does not listen, and the press is unread.
    let before = listening_of_s1(&place);
    stand_in(&place, "song", json!([{"click": "play"}]));
    let pressed = listening_of_s1(&place).expect("the press touched the session's log");
    assert_eq!(
        before, None,
        "a session whose log the canvas does not hold yet is not listed"
    );
    assert_eq!(
        pressed,
        json!({"session": "s1", "watches": 0, "waiting": 0, "read": 0, "newest": 1, "looked": null}),
        "not listening, and the press unread"
    );

    // 2. `canvas events` reads it.
    let asked = unix_now();
    let page = place.run(&["events", "--session", "s1"]);
    assert_eq!(result(&page)["next"], 1);
    let read = listening_of_s1_once(&place, |now| now["read"] == 1);
    assert_eq!((&read["read"], &read["newest"]), (&json!(1), &json!(1)));
    let looked = read["looked"].as_f64().expect("looked, once answered");
    assert!(
        looked >= asked - 0.01 && looked <= unix_now() + 0.01,
        "{looked} after {asked}"
    );

    // 3. A watch open: listening. Closed: it looked until then, and listens 10 seconds more at most.
    let mut watch = UnixStream::connect(place.socket()).unwrap();
    let call = Call::new(Some(Id::new("s1").unwrap()), Request::Watch { since: 1 });
    writeln!(watch, "{}", serde_json::to_string(&call).unwrap()).unwrap();
    let mut answer = String::new();
    BufReader::new(watch.try_clone().unwrap())
        .read_line(&mut answer)
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&answer).unwrap(),
        json!({"ok": true, "result": {"since": 1, "dropped": 0}})
    );
    let watching = listening_of_s1(&place).unwrap();
    let closed_at = unix_now();
    drop(watch);
    let until = Instant::now() + Duration::from_secs(10);
    let closed = loop {
        let now = listening_of_s1(&place).unwrap();
        if now["watches"] == 0 {
            break now;
        }
        assert!(
            Instant::now() < until,
            "the closed watch is let go of: {now}"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(watching["watches"], 1, "{watching}");
    assert_eq!(closed["waiting"], 0);
    let ended = closed["looked"].as_f64().unwrap();
    assert!(
        ended >= closed_at - 0.01 && ended <= unix_now() + 0.01,
        "the watch's end is its last look, from which the session listens 10 seconds more: {ended}, closed at \
         {closed_at}"
    );

    // 4. A chat line by the stand-in is `canvas say --wait`'s reply: given to the agent, so read.
    let asking = on_a_thread(
        &place,
        &["say", "talk", "--stdin", "--wait", "20"],
        b"Shall I start?\n",
    );
    let until = Instant::now() + Duration::from_secs(20);
    while entries(&place) < 1 {
        assert!(Instant::now() < until, "the agent's line did not come");
        thread::sleep(Duration::from_millis(20));
    }
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "Yes, start."}]),
    );
    let asked = asking.join().unwrap();
    let reply = &result(&asked)["reply"];
    assert_eq!(reply["by"], "stand_in", "{reply}");
    let seq = reply["seq"].as_u64().unwrap();
    let chatted = listening_of_s1_once(&place, |now| now["read"] == seq);
    assert_eq!(
        (&chatted["read"], &chatted["newest"]),
        (&json!(seq), &json!(seq))
    );
    let feeds: Value = serde_json::from_slice(
        &fs::read(
            place
                .dir
                .join("data/symbios-canvas/boards/s1/talk/feeds.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let kept = &feeds["feeds"]["chat"]["entries"];
    assert_eq!(
        kept[0].get("event"),
        None,
        "the agent's line keeps no event: {kept}"
    );
    assert_eq!(
        kept[1]["event"], seq,
        "the stand-in's keeps its chat event's number, which was read"
    );

    // 5. After a restart, what the agent was given is still read.
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let kept_read = fs::read_to_string(place.state().join("events").join("s1.read.json")).unwrap();
    assert_eq!(
        kept_read,
        format!(r#"{{"format":1,"session":"s1","read":[[1,{seq}]]}}"#)
    );
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    assert_eq!(
        listening_of_s1(&place),
        None,
        "its log is read when it is first touched"
    );
    let from = seq.to_string();
    let nothing = place.run(&["events", "--since", &from, "--session", "s1"]);
    assert_eq!(result(&nothing)["events"], json!([]));
    let back = listening_of_s1(&place).unwrap();
    assert_eq!((&back["read"], &back["newest"]), (&json!(seq), &json!(seq)));
    assert_eq!(back["watches"], 0);
}

/// A canvas with session `s1`'s boards `song`, a button `play`, and `talk`, a chat, for the tests of what was read
/// (canvas #46): its process id.
fn song_and_talk(place: &Place) -> u32 {
    let started = pid(result(&place.run(&["start"])));
    place.watch(started);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [{"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}],
            "state": {"plays": 0}
        })
        .to_string(),
    )
    .unwrap();
    let path = document.to_str().unwrap();
    assert!(
        place
            .run(&["board", "apply", "song", "--file", path, "--session", "s1"])
            .is_ok()
    );
    assert!(place.run(&["chat", "talk", "--session", "s1"]).is_ok());
    started
}

#[test]
fn a_press_while_say_wait_waits_for_the_reply_stays_unread_and_the_reply_is_read_once_say_printed_it()
 {
    let place = Place::new("heard-say");
    let started = song_and_talk(&place);
    let asking = on_a_thread(
        &place,
        &["say", "talk", "--stdin", "--wait", "20"],
        b"Shall I start?\n",
    );
    let until = Instant::now() + Duration::from_secs(20);
    while entries(&place) < 1 {
        assert!(Instant::now() < until, "the agent's line did not come");
        thread::sleep(Duration::from_millis(20));
    }
    let waits = listening_of_s1_once(&place, |now| now["waiting"] == 1);

    // A press on another board while `say --wait` waits: its page carries it, as a peek, and `say` reads on.
    stand_in(&place, "song", json!([{"click": "play"}]));
    let pressed = listening_of_s1_once(&place, |now| now["newest"] == 1 && now["waiting"] == 1);
    thread::sleep(Duration::from_millis(300));
    let still = listening_of_s1(&place).unwrap();
    stand_in(
        &place,
        "talk",
        json!([{"chat": "chat", "text": "Yes, start."}]),
    );
    let asked = asking.join().unwrap();
    let reply = &result(&asked)["reply"];
    let seq = reply["seq"].as_u64().unwrap();
    let replied = listening_of_s1_once(&place, |now| now["read"] == seq);
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(started));
    let kept_read = fs::read_to_string(place.state().join("events").join("s1.read.json")).unwrap();

    assert_eq!(waits["read"], 0, "{waits}");
    assert_eq!(
        (&pressed["read"], &still["read"]),
        (&json!(0), &json!(0)),
        "the press is not read: {still}"
    );
    assert!(
        still["looked"].is_f64(),
        "the peek's page was a look: {still}"
    );
    assert_eq!(
        (reply["by"].as_str(), seq),
        (Some("stand_in"), 2),
        "{reply}"
    );
    assert_eq!(replied["newest"], 2);
    assert_eq!(
        kept_read, r#"{"format":1,"session":"s1","read":[[2,2]]}"#,
        "only the reply was given to the agent"
    );
}

#[test]
fn a_waiting_events_call_whose_client_went_stops_listening_at_once_and_a_later_press_stays_unread()
{
    let place = Place::new("heard-gone");
    song_and_talk(&place);
    // A press first, so that the canvas holds the session's log; read by nobody.
    stand_in(&place, "song", json!([{"click": "play"}]));
    // An agent's `canvas events --wait 30`, killed after a second, as a harness interrupt would.
    let mut waiting = UnixStream::connect(place.socket()).unwrap();
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::Events {
            since: 1,
            wait_secs: 30,
            peek: false,
            until: None,
        },
    );
    writeln!(waiting, "{}", serde_json::to_string(&call).unwrap()).unwrap();
    let waits = listening_of_s1_once(&place, |now| now["waiting"] == 1);
    thread::sleep(Duration::from_secs(1));
    let killed = Instant::now();
    drop(waiting);
    let gone = listening_of_s1_once(&place, |now| now["waiting"] == 0);
    let noticed = killed.elapsed();
    stand_in(&place, "song", json!([{"click": "play"}]));
    thread::sleep(Duration::from_millis(300));
    let after = listening_of_s1(&place).unwrap();

    assert_eq!(waits["looked"], Value::Null, "{waits}");
    assert!(noticed < Duration::from_secs(2), "{noticed:?}");
    assert_eq!(
        gone["looked"],
        Value::Null,
        "a call whose client went is no look: {gone}"
    );
    assert_eq!(
        after,
        json!({"session": "s1", "watches": 0, "waiting": 0, "read": 0, "newest": 2, "looked": null}),
        "the later press is unread, and nobody listens"
    );
}

/// The done test of canvas #49: a clock at 90 beats a minute, played from the command line, read against the system's
/// clock over several seconds, with a cue every beat whose events are timed as they reach a waiting agent; then what
/// pause, seek and toggle answer, and the clock standing still after a restart. The worst offsets are printed, which
/// `--nocapture` shows; the bounds asserted are loose, as a test machine may be loaded.
#[test]
fn a_clock_keeps_to_the_system_clock_its_cues_come_on_the_beat_and_it_stands_still_after_a_restart()
{
    const TEMPO: f64 = 90.0;
    const BEATS: usize = 9;
    let beat_secs = 60.0 / TEMPO;
    let place = Place::new("clock");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({"title": "Song", "items": [
            {"id": "go", "content": {"kind": "transport", "label": "Song", "clock": "song"}}
        ], "clocks": {"song": {"tempo": TEMPO, "loop": [0, 64], "cues": [
            {"every": 1, "do": [{"send": "beat"}]}
        ]}}})
        .to_string(),
    )
    .unwrap();
    let applied = s1(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let standing = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
    assert_eq!(
        standing,
        json!({"playing": false, "position": 0, "tempo": 90})
    );

    // The agent waits for the beats' events on a thread of its own, and notes when each page reaches it.
    let vars = place.vars();
    let agent = thread::spawn(move || {
        let mut since = 0;
        let mut arrived: Vec<(Value, f64)> = Vec::new();
        let until = Instant::now() + Duration::from_secs(30);
        while arrived.len() < BEATS && Instant::now() < until {
            let line: Vec<String> = [
                "events",
                "--since",
                &since.to_string(),
                "--wait",
                "10",
                "--session",
                "s1",
            ]
            .map(String::from)
            .to_vec();
            let output = run(&line, &Env::new(vars.clone(), None));
            let at = unix_now();
            let Answer::Done(page) = output.answer() else {
                panic!("{:?}", output.answer());
            };
            since = page["next"].as_u64().unwrap();
            for event in page["events"].as_array().unwrap() {
                arrived.push((event.clone(), at));
            }
        }
        arrived
    });
    thread::sleep(Duration::from_millis(300));

    let before = unix_now();
    let played = result(&s1(&["clock", "song", "song", "play"])).clone();
    let after = unix_now();
    // The canvas set the clock going between the two.
    let started = f64::midpoint(before, after);
    let bracket = after - before;
    assert_eq!(played["playing"], true);
    assert_eq!(played["tempo"], 90);

    // The position read now and then over several seconds, against the time passed on the system's clock. Each
    // read is held to what it can tell: the canvas read the clock somewhere within the read's round trip, and set it
    // going somewhere within the play's, so only what lies past half of both is the clock's own error.
    let mut worst_position: f64 = 0.0;
    let mut worst_beyond: f64 = f64::NEG_INFINITY;
    let mut worst_trip: f64 = 0.0;
    let mut reads = 0;
    let reading_until = Instant::now() + Duration::from_secs_f64(beat_secs * BEATS as f64 - 0.2);
    while Instant::now() < reading_until {
        let asked = unix_now();
        let read = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
        let answered = unix_now();
        let expected = (f64::midpoint(asked, answered) - started) * TEMPO / 60.0;
        let off = (read["position"].as_f64().unwrap() - expected) * 60.0 / TEMPO;
        worst_position = worst_position.max(off.abs());
        worst_beyond = worst_beyond.max(off.abs() - (answered - asked + bracket) / 2.0);
        worst_trip = worst_trip.max(answered - asked);
        reads += 1;
        thread::sleep(Duration::from_millis(200));
    }
    let arrived = agent.join().unwrap();

    // Each beat's event, by the clock, at its beat, as the canvas recorded it and as it reached the agent.
    let mut worst_recorded: f64 = 0.0;
    let mut worst_arrival: f64 = 0.0;
    assert!(arrived.len() >= BEATS, "{arrived:?}");
    for (index, (event, at)) in arrived.iter().take(BEATS).enumerate() {
        assert_eq!(event["by"], "clock", "{event}");
        assert_eq!(event["kind"], "send");
        let beat = index as f64;
        assert_eq!(
            event["payload"],
            json!({"what": "beat", "values": {}, "clock": "song", "beat": index})
        );
        let due = started + beat * beat_secs;
        worst_recorded = worst_recorded.max((event["time"].as_f64().unwrap() - due).abs());
        // A page that reached the agent before the beat was due would be a cue run early.
        assert!(
            *at + 0.005 >= due - bracket,
            "beat {index} reached the agent {}s early",
            due - at
        );
        worst_arrival = worst_arrival.max(at - due);
    }
    eprintln!(
        "clock at {TEMPO} beats a minute: {reads} reads over {:.1} s, the position at most {:.2} ms off the system \
         clock, at most {:.2} ms past what the reads can tell (each read's round trip at most {:.2} ms); {BEATS} cues \
         every beat: recorded at most {:.1} ms off their beat, reached the waiting agent at most {:.1} ms after it; \
         the play's own bracket {:.2} ms",
        beat_secs * BEATS as f64,
        worst_position * 1000.0,
        worst_beyond.max(0.0) * 1000.0,
        worst_trip * 1000.0,
        worst_recorded * 1000.0,
        worst_arrival * 1000.0,
        bracket * 1000.0
    );
    assert!(
        worst_beyond < 0.005,
        "the position strays {worst_beyond} s past what the reads can tell"
    );
    assert!(worst_recorded < 0.25, "a cue strays {worst_recorded} s");
    assert!(
        worst_arrival < 0.5,
        "a cue reaches the agent {worst_arrival} s late"
    );

    // Pause, seek and toggle each answer where the clock stands then; paused, it stands still.
    let paused = result(&s1(&["clock", "song", "song", "pause"])).clone();
    assert_eq!(paused["playing"], false);
    thread::sleep(Duration::from_millis(300));
    let still = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
    assert_eq!(still["position"], paused["position"]);
    let sought = result(&s1(&["clock", "song", "song", "seek", "4"])).clone();
    assert_eq!(
        sought,
        json!({"board": "song", "clock": "song", "playing": false, "position": 4, "tempo": 90})
    );
    let toggled = result(&s1(&["clock", "song", "song", "toggle"])).clone();
    assert_eq!(toggled["playing"], true);
    assert_eq!(
        code(&s1(&["clock", "song", "ghost", "play"])),
        Code::NoSuchClock
    );
    let events_before_stop = result(&s1(&["events", "--since", "0"]))["events"]
        .as_array()
        .unwrap()
        .len();

    // The canvas ends while the clock plays: it comes back standing still where it was.
    thread::sleep(Duration::from_millis(400));
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    let back = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
    thread::sleep(Duration::from_millis(500));
    let later = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
    assert_eq!(back["playing"], false, "{back}");
    let stood = back["position"].as_f64().unwrap();
    assert!(stood > 4.5 && stood < 6.0, "it stood where it was: {back}");
    assert_eq!(later, back, "and stands still");
    let events_after = result(&s1(&["events", "--since", "0"]))["events"]
        .as_array()
        .unwrap()
        .len();
    assert!(events_after >= events_before_stop);
}

/// The clocks of session `s1`'s board `board` after the stand-in's steps `input` ran on it, as [`stand_in`] sends them.
fn stand_in_clocks(place: &Place, board: &str, input: Value) -> Value {
    let call = Call::new(
        Some(Id::new("s1").unwrap()),
        Request::StandIn {
            board: Id::new(board).unwrap(),
            input: serde_json::from_value(input).unwrap(),
            size: None,
        },
    );
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result["clocks"].clone(),
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

#[test]
fn the_stand_in_plays_and_pauses_a_clock_with_its_transports_button_and_seeks_it_with_its_slider() {
    let place = Place::new("transport");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({"title": "Song", "items": [
            {"id": "go", "content": {"kind": "transport", "clock": "song", "range": [0, 16]}}
        ], "clocks": {"song": {"tempo": 60}}})
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "song",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());

    // The button is the first thing in the transport's top row, the slider its whole bottom row.
    let played = stand_in_clocks(&place, "song", json!([{"click": "go", "at": [0.02, 0.25]}]));
    let paused = stand_in_clocks(&place, "song", json!([{"click": "go", "at": [0.02, 0.25]}]));
    let sought = stand_in_clocks(&place, "song", json!([{"click": "go", "at": [0.5, 0.8]}]));
    let events =
        result(&place.run(&["events", "--since", "0", "--session", "s1"]))["events"].clone();

    assert_eq!(played["song"]["playing"], true, "{played}");
    assert_eq!(paused["song"]["playing"], false, "{paused}");
    let position = sought["song"]["position"].as_f64().unwrap();
    assert_eq!(sought["song"]["playing"], false, "{sought}");
    assert!(
        (position - 8.0).abs() < 1.0,
        "half way along a slider over 0 to 16: {sought}"
    );
    assert_eq!(
        events,
        json!([]),
        "the stand-in's use of a transport is no event"
    );
}

/// A board whose clock ticks ten times a second, each tick adding 1 to `x` while D is held on it and counting itself
/// in `ticks`; Enter starts the clock, and C works the operators of canvas #85 out into `out` and `drawn`.
fn held_board() -> Value {
    json!({
        "title": "Held",
        "items": [{"id": "says", "content": {"kind": "text", "text": "D moves x"}}],
        "state": {"x": 0, "ticks": 0, "out": "", "drawn": 0},
        "clocks": {"tick": {"tempo": 600, "cues": [{"every": 1, "do": [
            {"set": {"x": {"add": [{"value": "x"}, {"choose": [{"held": "D"}, 1, 0]}]}}},
            {"step": "ticks"}
        ]}]}},
        "keys": {
            "Enter": [{"clock": "tick", "transport": "play"}],
            "C": [{"set": {
                "out": {"format": [
                    "{} {} {} {} {} {} {} {} {} {} {} {}",
                    {"abs": -2}, {"floor": -1.5}, {"round": 2.5}, {"sqrt": 9}, {"sin": 90}, {"cos": 180},
                    {"atan2": [1, 0]}, {"min": [3, 1, 2]}, {"max": [3, 1, 2]}, {"clamp": [5, 0, 1]},
                    {"lookup": [1, "a", "b", "c"]}, {"len": "words"}
                ]},
                "drawn": {"random": [1]}
            }}]
        }
    })
}

#[test]
fn a_key_the_stand_in_holds_down_is_held_for_a_clocks_cues_on_its_board_alone_until_a_step_lets_it_go()
 {
    let place = Place::new("held");
    place.watch(pid(result(&place.run(&["start"]))));
    for board in ["held", "other"] {
        let file = place.dir.join(format!("{board}.json"));
        fs::write(&file, held_board().to_string()).unwrap();
        let applied = place.run(&[
            "board",
            "apply",
            board,
            "--file",
            file.to_str().unwrap(),
            "--session",
            "s1",
        ]);
        assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    }
    // The board's values once `holds` of them, read as the agent reads them, for at most 20 s.
    let values_once = |board: &str, what: &str, holds: &dyn Fn(&Value) -> bool| {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let got = place.run(&["state", "get", board, "--session", "s1"]);
            let values = result(&got)["state"].clone();
            if holds(&values) {
                return values;
            }
            assert!(Instant::now() < until, "{what} never came: {values}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    let count = |values: &Value, name: &str| values[name].as_u64().unwrap();

    // The operators work out in an action as they do anywhere, and a number drawn follows from its numbers alone.
    let started = stand_in(&place, "held", json!([{"key": "C"}, {"key": "Enter"}]));
    assert_eq!(started["out"], "2 -2 3 3 1 -1 90 1 3 1 b 5", "{started}");
    let drawn = started["drawn"].as_f64().unwrap();
    assert!((drawn - 0.413_226_753_873).abs() < 1e-11, "{started}");
    stand_in(&place, "other", json!([{"key": "Enter"}]));

    // No key is held: the clock ticks, and x stands.
    let idle = values_once("held", "three ticks", &|values| count(values, "ticks") >= 3);
    assert_eq!(idle["x"], 0, "{idle}");
    // The stand-in presses D and keeps it down: the call is over, and each tick after it finds the key held.
    stand_in(&place, "held", json!([{"key": "D", "hold": true}]));
    let moved = values_once("held", "x moving", &|values| count(values, "x") >= 3);
    assert!(count(&moved, "ticks") > count(&moved, "x"), "{moved}");
    // A step between changes nothing of it, and a step lets it go: x stands from then on.
    stand_in(&place, "held", json!([{"key": "C"}]));
    let further = values_once("held", "x moving on", &|values| {
        count(values, "x") >= count(&moved, "x") + 3
    });
    let let_go = stand_in(&place, "held", json!([{"key": "D", "hold": false}]));
    assert!(count(&let_go, "x") >= count(&further, "x"), "{let_go}");
    let after = values_once("held", "three ticks more", &|values| {
        count(values, "ticks") >= count(&let_go, "ticks") + 3
    });
    assert_eq!(after["x"], let_go["x"], "let go at {let_go}: {after}");
    // The key was held on the one board's page: the other board's clock ran all the while, and its x stood.
    let other = values_once("other", "the other board's ticks", &|values| {
        count(values, "ticks") >= 3
    });
    assert_eq!(other["x"], 0, "{other}");

    // A board cannot ask about a key with Ctrl or Shift, about Tab or the canvas's own keys, or about one egui
    // names none, nor may a clock's tempo read a key: told alike by both sides, each at its place.
    let mut faulty = held_board();
    faulty["items"][0]["live"] = json!({"text": {"choose": [{"held": "Tab"}, "a", "b"]}});
    faulty["keys"]["A"] = json!([{"set": {"x": {"choose": [{"held": "Ctrl+W"}, 1, 0]}}}]);
    faulty["keys"]["B"] = json!([{"set": {"x": {"choose": [{"held": "F5"}, 1, 0]}}}]);
    faulty["keys"]["E"] = json!([{"set": {"x": {"choose": [{"held": "Fire"}, 1, 0]}}}]);
    faulty["clocks"]["tick"]["tempo"] = json!({"choose": [{"held": "Space"}, 120, 60]});
    let by_command_line = told_by_command_line(&place, "faulty", &faulty);
    assert_eq!(by_command_line, told_by_canvas(&place, "faulty", &faulty));
    let mut places: Vec<(&str, Code)> = by_command_line
        .iter()
        .map(|(at, _, code, _)| (at.as_str(), *code))
        .collect();
    places.sort_unstable_by_key(|(at, _)| *at);
    assert_eq!(
        places,
        [
            ("clocks.tick.tempo", Code::BadDocument),
            ("items[0]", Code::BadDocument),
            ("keys.A", Code::BadDocument),
            ("keys.B", Code::BadDocument),
            ("keys.E", Code::BadDocument),
        ],
        "{by_command_line:?}"
    );
    let about = |at: &str| {
        let (_, _, _, message) = by_command_line
            .iter()
            .find(|(place, ..)| place == at)
            .unwrap();
        message.as_str()
    };
    assert!(about("items[0]").starts_with("live.text: `held` asks about Tab"));
    assert!(about("keys.A").starts_with("keys.A[0]: set.x: `held` asks about `Ctrl+W`"));
    assert!(about("keys.B").starts_with("keys.B[0]: set.x: `held` asks about F5"));
    assert!(about("keys.E").starts_with("keys.E[0]: set.x: egui names no key `Fire`"));
    assert!(about("clocks.tick.tempo").contains("reads a key"));
}

/// The columns of the middle row of `picture` that `holds` takes: the first and the last.
fn columns_in_middle(
    picture: &image::RgbImage,
    holds: impl Fn([u8; 3]) -> bool,
) -> Option<(u32, u32)> {
    let rows: Vec<u32> = (0..picture.height())
        .filter(|row| (0..picture.width()).any(|column| holds(picture.get_pixel(column, *row).0)))
        .collect();
    let row = rows[rows.len() / 2];
    let columns: Vec<u32> = (0..picture.width())
        .filter(|column| holds(picture.get_pixel(*column, row).0))
        .collect();
    Some((*columns.first()?, *columns.last()?))
}

#[test]
fn a_playhead_crosses_its_drawing_in_time_with_its_clock_and_stands_where_the_clock_stands_when_paused()
 {
    let place = Place::rendering("tracks");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    // A drawing 640 units wide, its ground green, its playhead a blue bar 6 units wide round its group's 0, which a
    // track moves across it over 16 beats of a clock at 120 beats a minute.
    let document = json!({
        "title": "Song",
        "items": [{"id": "bars", "content": {"kind": "draw", "view": [0, 0, 640, 100], "shapes": [
            {"rect": [0, 0, 640, 100], "fill": "#00a000"},
            {"id": "playhead", "group": [{"rect": [-3, 0, 6, 100], "fill": "#0000ff"}]}
        ]}}],
        "clocks": {"song": {"tempo": 120}},
        "tracks": [{"clock": "song", "item": "bars", "shape": "playhead", "property": "move",
                    "keys": [[0, [0, 0]], [16, [640, 0]]]}]
    });
    let file = place.dir.join("song.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = s1(&["board", "apply", "song", "--file", file.to_str().unwrap()]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let read_back = result(&s1(&["board", "get", "song"]))["tracks"].clone();
    assert_eq!(read_back, document["tracks"]);
    let shot = |name: &str| {
        let out = place.dir.join(name);
        let taken = s1(&[
            "snapshot",
            "song",
            "--item",
            "bars",
            "--out",
            out.to_str().unwrap(),
            "--size",
            "800x200",
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        picture(&out, 800, 200)
    };
    let green = |[red, green, blue]: [u8; 3]| green > 120 && red < 60 && blue < 60;
    let blue = |[red, green, blue]: [u8; 3]| blue > 150 && red < 60 && green < 60;
    // The playhead's column, as the centre of its pixels, each pixel counted at its middle.
    let playhead = |picture: &image::RgbImage| {
        let (count, (x, _)) = centre_of(picture, blue);
        assert!(count > 100, "the playhead is drawn: {count} pixels");
        x + 0.5
    };

    let played = s1(&["clock", "song", "song", "play"]);
    assert!(played.is_ok(), "{:?}", played.answer());
    // A beat in, clear of the drawing's left edge, and another beat on: 40 units a beat.
    thread::sleep(Duration::from_millis(500));
    let first = shot("first.png");
    thread::sleep(Duration::from_millis(500));
    let second = shot("second.png");
    let paused = s1(&["clock", "song", "song", "pause"]);
    assert!(paused.is_ok(), "{:?}", paused.answer());
    let stands = result(&s1(&["state", "get", "song"]))["clocks"]["song"].clone();
    let still = shot("paused.png");
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        for (name, picture) in [("first", &first), ("second", &second), ("paused", &still)] {
            picture
                .save(dir.join(format!("playhead-{name}.png")))
                .unwrap();
        }
    }

    let (one, two) = (playhead(&first), playhead(&second));
    assert!(
        two > one + 20.0,
        "the second snapshot shows it further right: {one} then {two}"
    );
    assert_eq!(stands["playing"], false);
    let position = stands["position"].as_f64().unwrap();
    assert!(position > 0.0 && position < 16.0, "{stands}");
    // Where the drawing is in the picture: its green ground, which the playhead covers a bar of.
    let (left, right) = columns_in_middle(&still, green).expect("the ground is drawn");
    let scale = f64::from(right + 1 - left) / 640.0;
    let expected = f64::from(left) + position * 40.0 * scale;
    let column = playhead(&still);
    eprintln!(
        "playhead: {one:.2} then {two:.2} as the clock played; paused at beat {position:.4}, column {column:.2} for \
         {expected:.2} (the ground from {left} to {right}, {scale:.4} pixels a unit)"
    );
    assert!(
        (column - expected).abs() <= 1.0,
        "the playhead at column {column}, the position {position} puts it at {expected}"
    );
}

#[test]
fn a_strip_of_five_moments_of_a_running_progression_shows_the_playhead_at_five_places_and_moves_nothing()
 {
    let place = Place::rendering("strip");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    // As the playhead test's progression (#50), its view wide enough round its green ground of 640 units that the
    // playhead, a blue bar 6 units wide, is whole at both ends: a track moves it 40 units a beat over 16 beats.
    let document = json!({
        "title": "Song",
        "items": [{"id": "bars", "content": {"kind": "draw", "view": [-20, 0, 680, 100], "shapes": [
            {"rect": [0, 0, 640, 100], "fill": "#00a000"},
            {"id": "playhead", "group": [{"rect": [-3, 0, 6, 100], "fill": "#0000ff"}]}
        ]}}],
        "state": {"part": 0, "seen": false},
        // Were a moment's value set on the board, this would set another and record an event.
        "when": [{"changes": "part", "do": [{"set": {"seen": true}}, {"send": "part", "values": ["part"]}]}],
        "clocks": {"song": {"tempo": 120}},
        "tracks": [{"clock": "song", "item": "bars", "shape": "playhead", "property": "move",
                    "keys": [[0, [0, 0]], [16, [640, 0]]]}]
    });
    let file = place.dir.join("song.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = s1(&["board", "apply", "song", "--file", file.to_str().unwrap()]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let played = s1(&["clock", "song", "song", "play"]);
    assert!(played.is_ok(), "{:?}", played.answer());
    // The clock runs on through the strip at 2 beats a second: the time from before the first look at it to after
    // the last bounds how far it may go, which a moment's position reaching it would pass.
    let started = Instant::now();
    let before = result(&s1(&["state", "get", "song"])).clone();

    let out = place.dir.join("strip.png");
    let taken = s1(&[
        "snapshot",
        "song",
        "--item",
        "bars",
        "--out",
        out.to_str().unwrap(),
        "--size",
        "640x240",
        "--at",
        "0",
        "--at",
        "4",
        "--at",
        "8",
        "--at",
        "12",
        "--at",
        "16",
        "--state",
        "part=1",
    ]);
    assert!(taken.is_ok(), "{:?}", taken.answer());
    let answer = result(&taken).clone();
    let after = result(&s1(&["state", "get", "song"])).clone();
    let elapsed = started.elapsed().as_secs_f64();
    let events = result(&s1(&["events", "--since", "0"]))["events"].clone();
    let revision = result(&s1(&["board", "get", "song"]))["revision"].clone();

    // Five frames of 640x240 in one row, as 6 fit in 4,096 pixels, each under a band.
    assert_eq!(answer["moments"], 5, "{answer}");
    let frames = answer["frames"]
        .as_array()
        .expect("a strip says where its frames are");
    assert_eq!(frames.len(), 5);
    let band = frames[0]["band"].as_u64().unwrap();
    assert!(band >= 16, "a band of one line: {band}");
    assert_eq!(answer["width"], 3200);
    assert_eq!(answer["height"], 240 + band);
    let strip = picture(&out, 3200, 240 + u32::try_from(band).unwrap());
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        strip.save(dir.join("strip.png")).unwrap();
    }
    let beats = [0.0, 4.0, 8.0, 12.0, 16.0];
    let green = |[red, green, blue]: [u8; 3]| green > 120 && red < 60 && blue < 60;
    let blue = |[red, green, blue]: [u8; 3]| blue > 150 && red < 60 && green < 60;
    let crops: Vec<(image::RgbImage, image::RgbImage)> = frames
        .iter()
        .zip(beats)
        .enumerate()
        .map(|(index, (frame, beat))| {
            let at = |key: &str| u32::try_from(frame[key].as_u64().unwrap()).unwrap();
            assert_eq!(
                (
                    at("x"),
                    at("y"),
                    at("width"),
                    at("height"),
                    u64::from(at("band"))
                ),
                (
                    640 * u32::try_from(index).unwrap(),
                    at("band"),
                    640,
                    240,
                    band
                ),
                "{frame}"
            );
            assert_eq!(frame["words"], format!("song {beat}, part=1"), "{frame}");
            let board = image::imageops::crop_imm(&strip, at("x"), at("y"), 640, 240).to_image();
            let above = image::imageops::crop_imm(&strip, at("x"), 0, 640, at("band")).to_image();
            (board, above)
        })
        .collect();
    // Where the ground is, from the frame whose playhead stands in its middle, clear of both its ends; every frame
    // places the drawing alike.
    let (left, right) = columns_in_middle(&crops[2].0, green).expect("the ground is drawn");
    let scale = f64::from(right + 1 - left) / 640.0;
    let mut columns = Vec::new();
    for ((board, above), beat) in crops.iter().zip(beats) {
        let (count, (x, _)) = centre_of(board, blue);
        assert!(
            count > 100,
            "the playhead is drawn at beat {beat}: {count} pixels"
        );
        let column = x + 0.5;
        let expected = f64::from(left) + beat * 40.0 * scale;
        columns.push((beat, column, expected));
        // The band names its moment in the theme's text colour, over a ground of its own, and holds none of the board.
        let ground = above.get_pixel(above.width() - 1, 0).0;
        let words = above
            .pixels()
            .filter(|pixel| (0..3).any(|channel| pixel.0[channel].abs_diff(ground[channel]) > 50))
            .count();
        assert!(
            words > 30,
            "the band at beat {beat} shows its words: {words} pixels"
        );
        assert_eq!(
            above
                .pixels()
                .filter(|pixel| green(pixel.0) || blue(pixel.0))
                .count(),
            0
        );
    }
    eprintln!(
        "strip: the ground from {left} to {right}, {scale:.4} pixels a unit; {}",
        columns
            .iter()
            .map(|(beat, column, expected)| format!(
                "beat {beat}: column {column:.2} for {expected:.2}"
            ))
            .collect::<Vec<_>>()
            .join("; ")
    );
    for (beat, column, expected) in &columns {
        assert!(
            (column - expected).abs() <= 1.0,
            "the playhead at column {column} at beat {beat}, where its track puts it at {expected}"
        );
    }
    for (one, other) in crops.iter().zip(crops.iter().skip(1)) {
        assert_ne!(one.1, other.1, "each band names its own moment");
    }

    // Nothing of it reached the board: its clock plays on from where it stood, at its tempo, its values and revision
    // are as they were, no `when` ran, and no event was recorded.
    assert_eq!(before["clocks"]["song"]["playing"], true, "{before}");
    assert_eq!(after["clocks"]["song"]["playing"], true, "{after}");
    let (was, is) = (
        before["clocks"]["song"]["position"].as_f64().unwrap(),
        after["clocks"]["song"]["position"].as_f64().unwrap(),
    );
    assert!(is > was, "the clock ran on: {was} then {is}");
    assert!(
        is - was <= 2.0 * elapsed + 0.5,
        "the clock ran on at its tempo alone: {was} then {is} in {elapsed:.2} s"
    );
    assert_eq!(after["state"], before["state"]);
    assert_eq!(after["state"], json!({"part": 0, "seen": false}));
    assert_eq!(revision, 1);
    assert_eq!(events, json!([]), "the snapshot recorded no event");
}

#[test]
fn a_frame_of_a_strip_draws_an_item_alone_as_a_picture_of_its_size_does() {
    let place = Place::rendering("strip-feed");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    // A chat of more lines than its picture holds, which sticks to its newest line over its field, on a board with a
    // clock for the moments: the feed takes the height its picture leaves it, and a frame under a band is no taller.
    let document = json!({
        "title": "Talk",
        "items": [{"id": "chat", "title": "Chat", "content": {"kind": "feed", "chat": true}}],
        "clocks": {"song": {}}
    });
    let file = place.dir.join("talk.json");
    fs::write(&file, document.to_string()).unwrap();
    let applied = s1(&["board", "apply", "talk", "--file", file.to_str().unwrap()]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    for line in 1..=12 {
        let said = place.run_with_input(
            &["say", "talk", "--stdin", "--session", "s1"],
            format!("Line {line} of the talk.").as_bytes(),
        );
        assert!(said.is_ok(), "{:?}", said.answer());
    }
    let (one, two) = (place.dir.join("one.png"), place.dir.join("two.png"));
    let alone = s1(&[
        "snapshot",
        "talk",
        "--item",
        "chat",
        "--size",
        "400x300",
        "--out",
        one.to_str().unwrap(),
    ]);
    assert!(alone.is_ok(), "{:?}", alone.answer());
    let strip = s1(&[
        "snapshot",
        "talk",
        "--item",
        "chat",
        "--size",
        "400x300",
        "--out",
        two.to_str().unwrap(),
        "--at",
        "0",
        "--at",
        "1",
    ]);
    assert!(strip.is_ok(), "{:?}", strip.answer());
    let band = u32::try_from(result(&strip)["frames"][0]["band"].as_u64().unwrap()).unwrap();
    let one = picture(&one, 400, 300);
    let two = picture(&two, 800, 300 + band);
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        one.save(dir.join("feed-alone.png")).unwrap();
        two.save(dir.join("feed-strip.png")).unwrap();
    }
    for frame in 0..2 {
        let drawn = image::imageops::crop_imm(&two, 400 * frame, band, 400, 300).to_image();
        let off = drawn
            .pixels()
            .zip(one.pixels())
            .filter(|(this, that)| {
                (0..3).any(|channel| this.0[channel].abs_diff(that.0[channel]) > 2)
            })
            .count();
        assert!(
            off <= 400 * 300 / 200,
            "frame {frame} draws the feed as the picture of its size does: {off} pixels differ"
        );
    }
    // The feed fits its picture: its field is whole, and the picture's last rows, under it, are the ground alone.
    let ground = one.get_pixel(399, 299).0;
    let under = (290..300)
        .flat_map(|y| (0..400).map(move |x| (x, y)))
        .filter(|&(x, y)| one.get_pixel(x, y).0 != ground)
        .count();
    assert_eq!(
        under, 0,
        "the field is whole above the picture's bottom edge"
    );
}

/// The twelve-bar blues in A, written out, as `canvas guitar progression` takes it.
const BLUES: &str = "A7 | D7 | A7 | A7 | D7 | D7 | A7 | A7 | E7 | D7 | A7 | E7";

/// The blue of the light on the bar a progression plays, `#1c7ed6` at 0.4 over the dark theme's ground: blue above
/// red and green, which no gray of the chart is.
fn lit_blue([red, green, blue]: [u8; 3]) -> bool {
    blue >= red.saturating_add(20) && blue >= green.saturating_add(10)
}

/// The yellow of a frame on the dark theme, as the canvas shades the name `yellow`.
fn frame_yellow(pixel: [u8; 3]) -> bool {
    is_colour(pixel, [240, 215, 90])
}

/// The frames of the strip of moments `answer` describes, cut from the picture at `path`, in the order of the moments.
fn frames_of(answer: &Value, path: &Path) -> Vec<image::RgbImage> {
    let (width, height) = (
        u32::try_from(answer["width"].as_u64().unwrap()).unwrap(),
        u32::try_from(answer["height"].as_u64().unwrap()).unwrap(),
    );
    let strip = picture(path, width, height);
    answer["frames"]
        .as_array()
        .expect("a strip says where its frames are")
        .iter()
        .map(|frame| {
            let at = |key: &str| u32::try_from(frame[key].as_u64().unwrap()).unwrap();
            image::imageops::crop_imm(&strip, at("x"), at("y"), at("width"), at("height"))
                .to_image()
        })
        .collect()
}

#[test]
fn guitar_progression_in_numerals_is_the_blues_written_out_keeps_the_sliders_tempo_and_its_strips_show_it_in_step()
 {
    let place = Place::rendering("progression");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let board_png = place.dir.join("blues.png");

    // 1. The blues written out, and in numerals with --key A: the same board.
    let written = s1(&[
        "guitar",
        "progression",
        "blues",
        BLUES,
        "--key",
        "A",
        "--snapshot",
        board_png.to_str().unwrap(),
    ]);
    let numerals = s1(&[
        "guitar",
        "progression",
        "numerals",
        "I7 | IV7 | I7 | I7 | IV7 | IV7 | I7 | I7 | V7 | IV7 | I7 | V7",
        "--key",
        "A",
    ]);
    let (written, numerals) = (result(&written).clone(), result(&numerals).clone());
    assert_eq!(written["snapshot"]["ok"], true, "{written}");
    assert_eq!(written["chords"], numerals["chords"]);
    assert_eq!(written["chords"], json!(["A7", "D7", "E7"]));
    let (blues, in_numerals) = (
        result(&s1(&["board", "get", "blues"])).clone(),
        result(&s1(&["board", "get", "numerals"])).clone(),
    );
    for field in [
        "title", "layout", "items", "state", "keys", "clocks", "tracks",
    ] {
        assert_eq!(blues[field], in_numerals[field], "{field}");
    }
    assert!(blues["items"][3]["content"]["hash"].is_string(), "{blues}");

    // 2. The person sets the tempo with the slider, far from the 90 it starts at, about 219 at 0.9 of its width, and
    // the clock keeps to it: two looks at it a known time apart.
    let values = stand_in(
        &place,
        "blues",
        json!([{"click": "tempo", "at": [0.9, 0.5]}]),
    );
    let bpm = values["bpm"].as_f64().unwrap();
    assert!((200.0..=240.0).contains(&bpm), "{values}");
    assert!(s1(&["clock", "blues", "song", "seek", "0"]).is_ok());
    assert!(s1(&["clock", "blues", "song", "play"]).is_ok());
    let look = || {
        let before = Instant::now();
        let clock = result(&s1(&["state", "get", "blues"]))["clocks"]["song"].clone();
        (before, Instant::now(), clock)
    };
    let first = look();
    thread::sleep(Duration::from_millis(1500));
    let second = look();
    assert!(s1(&["clock", "blues", "song", "pause"]).is_ok());
    let position = |clock: &Value| clock["position"].as_f64().unwrap();
    let went = position(&second.2) - position(&first.2);
    let (least, most) = (
        second.0.duration_since(first.1).as_secs_f64(),
        second.1.duration_since(first.0).as_secs_f64(),
    );
    eprintln!(
        "tempo: the slider set {bpm} beats a minute; the clock went {went:.3} beats in {least:.3} to {most:.3} s"
    );
    assert_eq!(second.2["tempo"].as_f64(), Some(bpm), "{}", second.2);
    assert!(
        went >= bpm / 60.0 * least - 0.01 && went <= bpm / 60.0 * most + 0.01,
        "{went} beats at {bpm} beats a minute in {least} to {most} s"
    );

    // 3. A strip of the chords and one of the bars at beats 0, 14, 16, 32 and 44.
    let beats: [f64; 5] = [0.0, 14.0, 16.0, 32.0, 44.0];
    let strip = |item: &str, size: &str| {
        let out = place.dir.join(format!("{item}-strip.png"));
        let mut line = vec![
            "snapshot",
            "blues",
            "--item",
            item,
            "--out",
            out.to_str().unwrap(),
            "--size",
            size,
        ];
        for beat in ["0", "14", "16", "32", "44"] {
            line.extend(["--at", beat]);
        }
        let taken = s1(&line);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        frames_of(result(&taken), &out)
    };
    let chords = strip("chords", "800x300");
    let bars = strip("bars", "1000x360");
    let board_shot = image::open(&board_png).unwrap().to_rgb8();
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        board_shot.save(dir.join("progression-board.png")).unwrap();
        for (index, (chord, bar)) in chords.iter().zip(&bars).enumerate() {
            chord
                .save(dir.join(format!("progression-chords-{}.png", beats[index])))
                .unwrap();
            bar.save(dir.join(format!("progression-bars-{}.png", beats[index])))
                .unwrap();
        }
    }

    // The chord in the frame, by the strings its root's orange rings are on, a dot only that chord has: A7's on the A
    // string, D7's on the D string, E7's on both E strings. The frame is units 2 to 124 of the strip, whose strings
    // are 16 units apart from 32, at 1.5 points a unit.
    let mut seen = Vec::new();
    for (frame, beat) in chords.iter().zip(beats) {
        let [left, _, right, _] = bounds(frame, frame_yellow);
        let middle = (left + right + 1.0) / 2.0;
        assert!(
            (right + 1.0 - left - 124.0 * 1.5).abs() < 3.0,
            "the frame at beat {beat}: {left} to {right}"
        );
        let mut strings: Vec<i64> = patches(frame, root_orange, 15)
            .into_iter()
            .filter(|(_, (x, _))| *x > left && *x < right)
            .map(|(_, (x, _))| ((x + 0.5 - middle) / 1.5 + 63.0 - 32.0) / 16.0)
            .map(|string| string.round() as i64)
            .collect();
        strings.dedup();
        seen.push(match strings[..] {
            [1] => "A7",
            [2] => "D7",
            [0, 5] => "E7",
            _ => panic!("at beat {beat}, roots on the strings {strings:?}"),
        });
    }
    assert_eq!(seen, ["A7", "A7", "D7", "E7", "E7"]);

    // The bars: the light on the bar of each beat, and the playhead where its track puts it, within a pixel. The
    // light in the frame of beat 14, bar 4's, where the playhead lies inside it and covers neither of its edges,
    // places the drawing: bars 144 units wide from 10, lines 66 units apart, 36 units a beat, 1.5 points a unit. At
    // a bar's first beat the playhead covers the light's left edge, so each frame's light is found by its right edge,
    // its distance from the middle measured in that frame too.
    let light = |frame: &image::RgbImage| {
        let [left, top, right, bottom] = bounds(frame, lit_blue);
        (
            (left + right + 1.0) / 2.0,
            (top + bottom + 1.0) / 2.0,
            right + 1.0,
            right + 1.0 - left,
        )
    };
    let (x14, y14, right14, width) = light(&bars[1]);
    // The bar lines, a unit wide, cover its edges alike on both sides.
    assert!(
        (width - 144.0 * 1.5).abs() < 5.0,
        "the light is a bar wide: {width}"
    );
    let (origin, middle, half) = (x14 - (82.0 + 144.0 * 3.0) * 1.5, y14, right14 - x14);
    let mut columns = Vec::new();
    let mut lights = Vec::new();
    for (frame, beat) in bars.iter().zip(beats) {
        let (bar, row) = ((beat / 4.0).floor(), (beat / 16.0).floor());
        let (_, lit_y, lit_right, _) = light(frame);
        let lit_x = lit_right - half;
        let want_lit = (
            origin + (82.0 + 144.0 * (bar % 4.0)) * 1.5,
            middle + 66.0 * 1.5 * row,
        );
        lights.push((beat, lit_x - want_lit.0, lit_y - want_lit.1));
        assert!(
            (lit_x - want_lit.0).abs() <= 1.0 && (lit_y - want_lit.1).abs() <= 1.0,
            "the light at beat {beat}: {:?} for {want_lit:?}",
            (lit_x, lit_y)
        );
        let (count, (x, y)) = centre_of(frame, root_orange);
        assert!(
            count > 50,
            "the playhead is drawn at beat {beat}: {count} pixels"
        );
        let column = x + 0.5;
        let expected = origin + (10.0 + 36.0 * (beat % 16.0)) * 1.5;
        columns.push((beat, column, expected));
        assert!(
            (y + 0.5 - (middle + 66.0 * 1.5 * row)).abs() <= 1.0,
            "the playhead on line {row} at beat {beat}: {y}"
        );
    }
    eprintln!(
        "progression strip, the chart from x {origin:.2}: {}; the light's offsets {}",
        columns
            .iter()
            .map(|(beat, column, expected)| format!(
                "beat {beat}: column {column:.2} for {expected:.2}, off by {:.2}",
                column - expected
            ))
            .collect::<Vec<_>>()
            .join("; "),
        lights
            .iter()
            .map(|(beat, x, y)| format!("beat {beat}: {x:.2}, {y:.2}"))
            .collect::<Vec<_>>()
            .join("; ")
    );
    for (beat, column, expected) in &columns {
        assert!(
            (column - expected).abs() <= 1.0,
            "the playhead at column {column} at beat {beat}, where its track puts it at {expected}"
        );
    }
}

#[test]
fn guitar_progression_of_two_parts_loops_the_part_picked_and_the_whole_song_seeks_nothing() {
    let place = Place::new("progression-loop");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let file = place.dir.join("blues.txt");
    fs::write(
        &file,
        "title: Blues in A\nkey: A\n[Verse]\n| I7 | IV7 | I7 | I7 |\n| IV7 | IV7 | I7 | I7 |\n[Turnaround]\n\
         | V7 | IV7 | I7 | V7 |\n",
    )
    .unwrap();
    let applied = s1(&[
        "guitar",
        "progression",
        "loop",
        "--file",
        file.to_str().unwrap(),
        "--tempo",
        "240",
    ]);
    assert_eq!(
        result(&applied)["parts"],
        json!([{"label": "Verse", "from": 0, "to": 32}, {"label": "Turnaround", "from": 32, "to": 48}])
    );
    let clock = || result(&s1(&["state", "get", "loop"])).clone();
    // Plays for `secs` seconds and pauses, and gives the positions it looked at, each 50 ms apart.
    let played = |secs: f64| {
        assert!(s1(&["clock", "loop", "song", "play"]).is_ok());
        let started = Instant::now();
        let mut positions = Vec::new();
        while started.elapsed().as_secs_f64() < secs {
            positions.push(clock()["clocks"]["song"]["position"].as_f64().unwrap());
            thread::sleep(Duration::from_millis(50));
        }
        assert!(s1(&["clock", "loop", "song", "pause"]).is_ok());
        positions
    };
    // Whether the clock came back: a look well behind the one before it.
    let came_back = |positions: &[f64]| positions.windows(2).any(|pair| pair[1] < pair[0] - 8.0);

    // 1. The turnaround, bars 9-12, the part that ends where the song does: picking it seeks to its start, and the
    // clock at 4 beats a second comes back to bar 9 at its end and never reaches bar 1.
    assert!(s1(&["state", "set", "loop", "part=32"]).is_ok());
    let picked = clock();
    assert_eq!(picked["state"]["part"], 32, "{picked}");
    assert_eq!(picked["clocks"]["song"]["position"], 32.0, "{picked}");
    let turnaround = played(5.5);
    eprintln!("the turnaround looped: {turnaround:?}");
    assert!(
        turnaround.iter().all(|at| (32.0..=48.0).contains(at)),
        "{turnaround:?}"
    );
    assert!(came_back(&turnaround), "{turnaround:?}");

    // The arrows wrap round the part looped: with the clock paused in bar 12, ArrowRight goes to bar 9, and from
    // there ArrowLeft to bar 12.
    assert!(s1(&["clock", "loop", "song", "seek", "45"]).is_ok());
    let position = |clocks: &Value| clocks["song"]["position"].as_f64().unwrap();
    let right = stand_in_clocks(&place, "loop", json!([{"key": "ArrowRight"}]));
    let left = stand_in_clocks(&place, "loop", json!([{"key": "ArrowLeft"}]));
    eprintln!(
        "the arrows from beat 45: right to {}, then left to {}",
        position(&right),
        position(&left)
    );
    assert_eq!(
        (position(&right), position(&left)),
        (32.0, 44.0),
        "{right} {left}"
    );
    assert_eq!(right["song"]["playing"], false, "{right}");

    // 2. The whole song seeks nothing.
    let stood = clock()["clocks"]["song"]["position"].as_f64().unwrap();
    assert!(s1(&["state", "set", "loop", "part=-1"]).is_ok());
    assert_eq!(clock()["clocks"]["song"]["position"].as_f64(), Some(stood));

    // 3. The verse, bars 1-8, whose cue is at its end, at 16 beats a second as an agent may set it: it comes back to
    // bar 1 and never reaches bar 9.
    assert!(s1(&["state", "set", "loop", "bpm=960", "part=0"]).is_ok());
    assert_eq!(clock()["clocks"]["song"]["position"], 0.0);
    let verse = played(3.0);
    eprintln!("the verse looped: {verse:?}");
    assert!(
        verse.iter().all(|at| (0.0..=32.0).contains(at)),
        "{verse:?}"
    );
    assert!(came_back(&verse), "{verse:?}");
}

/// The pink of the block the slides test writes, a colour no theme draws.
fn block_pink([red, green, blue]: [u8; 3]) -> bool {
    red > 200 && green < 80 && blue > 160
}

/// The Markdown of the ten-page deck of the slides test: builds on the second page (2), the fifth (3) and the eighth
/// (1), and a PNG on the sixth, with `fifth` as the words of the fifth page's first step.
fn ten_pages(fifth: &str) -> String {
    let mut deck = String::from("---\ntitle: Ten pages\n---\n");
    for page in 0..10 {
        let words = match page {
            4 => fifth.to_owned(),
            5 => "![a pink block](block.png)\n\nUnder the block.".to_owned(),
            _ => format!("The words of page {}.", page + 1),
        };
        deck.push_str(&format!("\n# Page {}\n\n{words}\n", page + 1));
        let builds = match page {
            1 => 2,
            4 => 3,
            7 => 1,
            _ => 0,
        };
        for build in 1..=builds {
            deck.push_str(&format!(
                "\n. . .\n\n- build {build} of page {}, with words long enough to see\n",
                page + 1
            ));
        }
        if page < 9 {
            deck.push_str("\n---\n");
        }
    }
    deck
}

#[test]
fn slides_turns_a_ten_page_deck_by_keys_and_buttons_through_its_builds_and_an_edit_between_two_steps_keeps_the_place()
 {
    use symbios_canvas_protocol::{ContentHash, Expression, StateValue};

    let place = Place::rendering("slides");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let block = image::RgbImage::from_pixel(240, 120, image::Rgb([230, 30, 200]));
    fs::write(place.dir.join("block.png"), png_of(&block)).unwrap();
    let file = place.dir.join("deck.md");
    let fifth = "The words of page 5.";
    fs::write(&file, ten_pages(fifth)).unwrap();
    let file = file.to_str().unwrap();
    let start_png = place.dir.join("start.png");
    let applied = s1(&[
        "slides",
        "deck",
        "--file",
        file,
        "--show",
        "--snapshot",
        start_png.to_str().unwrap(),
    ]);
    let applied = result(&applied).clone();
    assert_eq!(applied["revision"], 1, "{applied}");
    assert_eq!(applied["snapshot"]["ok"], true, "{applied}");
    let builds: Vec<u64> = applied["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| page["builds"].as_u64().unwrap())
        .collect();
    assert_eq!(builds, [0, 2, 0, 0, 3, 0, 0, 1, 0, 0]);
    assert_eq!(applied["cut"], "rules");
    assert_eq!(
        applied["pages"][5]["items"],
        json!(["p5-0", "p5-0-2", "p5-0-3"])
    );
    assert_eq!(applied["pages"][3]["heading"], "Page 4");
    let board = result(&s1(&["board", "get", "deck"])).clone();
    assert_eq!(board["title"], "Ten pages");

    // The count's words, as the canvas works them out from its live Markdown, at each value of `slide`.
    let count = board["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "count")
        .unwrap();
    let words: Expression = serde_json::from_value(count["live"]["markdown"].clone()).unwrap();
    let says = |slide: f64| {
        let value = StateValue::Number(slide);
        match words.eval(&|_| Some(&value)) {
            Some(StateValue::Text(text)) => text,
            other => panic!("{other:?}"),
        }
    };
    let count_shot = |name: &str| {
        let out = place.dir.join(name);
        let taken = s1(&[
            "snapshot",
            "deck",
            "--item",
            "count",
            "--out",
            out.to_str().unwrap(),
        ]);
        assert!(taken.is_ok(), "{:?}", taken.answer());
        image::open(&out).unwrap().to_rgb8()
    };
    let slide_of = |state: &Value| state["slide"].as_f64().unwrap();

    // Every place, in order: each page's start, and its builds.
    let places: Vec<f64> = builds
        .iter()
        .enumerate()
        .flat_map(|(page, count)| (0..=*count).map(move |build| page as f64 + build as f64 / 64.0))
        .collect();
    assert_eq!(places.len(), 16);
    let mut shots = std::collections::HashMap::new();
    let mut counts = Vec::new();
    let shoot = |name: &str| board_shot(&place, "deck", &format!("{name}.png"));
    shots.insert("start", shoot("start-again"));
    counts.push(count_shot("count-1.png"));

    // 1. Forward by the keys and the button in turn, to the end: `slide` and the count after each press.
    let forward = [
        json!({"key": "ArrowRight"}),
        json!({"click": "next"}),
        json!({"key": "Space"}),
        json!({"key": "PageDown"}),
    ];
    for (press, want) in places.iter().enumerate().skip(1) {
        let input = &forward[press % forward.len()];
        let state = stand_in(&place, "deck", json!([input]));
        let at = slide_of(&state);
        assert_eq!(at, *want, "press {press}, {input}");
        assert_eq!(says(at), format!("{} / 10", want.floor() + 1.0), "at {at}");
        if want.fract() == 0.0 {
            counts.push(count_shot(&format!("count-{}.png", want + 1.0)));
        }
        match press {
            2 => shots.insert("page2-build1", shoot("page2-build1")),
            3 => shots.insert("page2-built", shoot("page2-built")),
            10 => shots.insert("page6", shoot("page6")),
            _ => None,
        };
        if press == 1 {
            shots.insert("page2", shoot("page2"));
        }
    }
    let end = *places.last().unwrap();
    // On the last page, Next's key leaves the value as it is, and its button is greyed.
    let stays = stand_in(&place, "deck", json!([{"key": "ArrowRight"}]));
    assert_eq!(slide_of(&stays), end);
    let greyed = stand_in_fails(&place, "deck", json!([{"click": "next"}]));
    assert_eq!(greyed.code, Code::BadRequest, "{greyed:?}");

    // 2. Back by the keys and the button in turn, to the start: a page's start goes to the page before, fully built.
    let backward = [
        json!({"key": "ArrowLeft"}),
        json!({"click": "back"}),
        json!({"key": "PageUp"}),
    ];
    for (press, want) in places.iter().rev().enumerate().skip(1) {
        let input = &backward[press % backward.len()];
        let state = stand_in(&place, "deck", json!([input]));
        let at = slide_of(&state);
        assert_eq!(at, *want, "back press {press}, {input}");
        assert_eq!(says(at), format!("{} / 10", want.floor() + 1.0), "at {at}");
        let page = want.floor() as usize;
        // The count drawn at a page's last place going back, the place it shows the page's number from, is the one
        // drawn going forward.
        if *want
            == places
                .iter()
                .rev()
                .find(|place| place.floor() as usize == page)
                .copied()
                .unwrap()
        {
            let drawn = count_shot(&format!("count-{}-back.png", page + 1));
            let (same, other) = (
                differ(&drawn, &counts[page]),
                counts
                    .get(page + 1)
                    .map_or(usize::MAX, |next| differ(&drawn, next)),
            );
            assert!(
                same < 10 && other > 20,
                "the count on page {}: {same} pixels from its forward picture, {other} from the next page's",
                page + 1
            );
        }
        if *want == 1.0 + 1.0 / 64.0 {
            shots.insert("page2-back", shoot("page2-back"));
        }
    }
    let greyed = stand_in_fails(&place, "deck", json!([{"click": "back"}]));
    assert_eq!(greyed.code, Code::BadRequest, "{greyed:?}");
    let ended = stand_in(&place, "deck", json!([{"key": "End"}]));
    let home = stand_in(&place, "deck", json!([{"key": "Home"}]));
    assert_eq!((slide_of(&ended), slide_of(&home)), (end, 0.0));

    // 3. What the snapshots show: a page's start, its builds as they come, and a Back to the first build as it was.
    let start = image::open(&start_png).unwrap().to_rgb8();
    assert!(
        differ(&start, &shots["start"]) < 10,
        "the board at its start"
    );
    let (page2, build1, built, back) = (
        &shots["page2"],
        &shots["page2-build1"],
        &shots["page2-built"],
        &shots["page2-back"],
    );
    let (turned, first_build, second_build, same_back) = (
        differ(&start, page2),
        differ(page2, build1),
        differ(build1, built),
        differ(build1, back),
    );
    eprintln!(
        "slides: {turned} pixels differ from page 1 to page 2, {first_build} with its first build, \
         {second_build} with its second, and {same_back} between the first build and the Back to it"
    );
    assert!(turned > 200 && first_build > 200 && second_build > 200);
    assert!(same_back < 10, "the Back hid the second build");
    // A build shows below what came before it: the rows above the first build are the page's as it started.
    let (_, rows) = page2.dimensions();
    let first_row = (0..rows)
        .find(|row| {
            (0..page2.width()).any(|x| page2.get_pixel(x, *row) != build1.get_pixel(x, *row))
        })
        .unwrap();
    assert!(first_row > 100, "the first build starts at row {first_row}");
    let (pink, _) = centre_of(&shots["page6"], block_pink);
    let (no_pink, _) = centre_of(&start, block_pink);
    assert!(
        pink > 20_000 && no_pink == 0,
        "{pink} pink pixels on page 6, {no_pink} on page 1"
    );
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        for (name, shot) in &shots {
            shot.save(dir.join(format!("slides-{name}.png"))).unwrap();
        }
    }

    // 4. The agent sends the person to the fifth page, who steps to its first build; the agent edits the page's words
    // and runs the command again: the page shows the new words, and `slide` stays, so that Next goes on from there.
    assert!(s1(&["state", "set", "deck", "slide=4"]).is_ok());
    let stepped = stand_in(&place, "deck", json!([{"key": "ArrowRight"}]));
    assert_eq!(slide_of(&stepped), 4.0 + 1.0 / 64.0);
    let before = shoot("page5-before");
    let changed = "The words of page 5, changed by the agent between two steps.";
    fs::write(place.dir.join("deck.md"), ten_pages(changed)).unwrap();
    let again = result(&s1(&["slides", "deck", "--file", file])).clone();
    assert_eq!(
        (&again["revision"], &again["changed"]),
        (&json!(2), &json!(true)),
        "{again}"
    );
    let after = shoot("page5-after");
    let state = result(&s1(&["state", "get", "deck"])).clone();
    assert_eq!(
        state["state"]["slide"].as_f64(),
        Some(4.0 + 1.0 / 64.0),
        "{state}"
    );
    let board = result(&s1(&["board", "get", "deck"])).clone();
    let hash = |id: &str| {
        board["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()["content"]["hash"]
            .clone()
    };
    assert_eq!(
        hash("p4-0"),
        json!(ContentHash::of(format!("# Page 5\n\n{changed}").as_bytes()).to_string())
    );
    assert_eq!(
        hash("p3-0"),
        json!(ContentHash::of(b"# Page 4\n\nThe words of page 4.").to_string())
    );
    let edited = differ(&before, &after);
    assert!(edited > 100, "{edited} pixels show the edit");
    if let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from) {
        before.save(dir.join("slides-page5-before.png")).unwrap();
        after.save(dir.join("slides-page5-after.png")).unwrap();
    }
    let next = stand_in(&place, "deck", json!([{"click": "next"}]));
    assert_eq!(slide_of(&next), 4.0 + 2.0 / 64.0);

    // 5. The same file again makes no revision.
    let same = result(&s1(&["slides", "deck", "--file", file])).clone();
    assert_eq!(
        (&same["revision"], &same["changed"]),
        (&json!(2), &json!(false)),
        "{same}"
    );
}

#[test]
fn the_full_view_follows_board_show_full_and_the_stand_ins_f5_and_escape_and_leaves_the_decks_keys_and_pictures_be()
 {
    let place = Place::rendering("full");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let file = place.dir.join("deck.md");
    fs::write(
        &file,
        "# One\n\nThe first page.\n\n---\n\n# Two\n\nThe second page.\n",
    )
    .unwrap();
    let file = file.to_str().unwrap();

    // `canvas slides` gives its deck the owner's page, or the one `--size` names, and says which.
    let applied = result(&s1(&["slides", "deck", "--file", file])).clone();
    assert_eq!(applied["size"], json!([1280, 720]), "{applied}");
    let sized = result(&s1(&[
        "slides", "square", "--file", file, "--size", "800x800",
    ]))
    .clone();
    assert_eq!(sized["size"], json!([800, 800]), "{sized}");
    let board = result(&s1(&["board", "get", "square"])).clone();
    assert_eq!(
        board["layout"]["column"][1]["size"],
        json!([800.0, 800.0]),
        "{board}"
    );
    let wrong = s1(&["slides", "deck", "--file", file, "--size", "100x100"]);
    assert_eq!(code(&wrong), Code::BadArguments);
    assert!(result(&s1(&["board", "new", "plan", "--title", "Plan"])).is_object());

    // `board show` leaves the view as it is without a flag, and answers whether the full view is on.
    let full_of = |line: &[&str]| {
        let mut words = vec!["board", "show"];
        words.extend(line);
        let shown = result(&s1(&words)).clone();
        shown["full"]
            .as_bool()
            .unwrap_or_else(|| panic!("no full in {shown}"))
    };
    assert!(!full_of(&["deck"]));
    let normal = board_shot(&place, "deck", "normal.png");
    assert!(full_of(&["deck", "--full"]));
    assert!(full_of(&["deck"]), "a bare show keeps the full view on");
    let both = s1(&["board", "show", "deck", "--full", "--no-full"]);
    assert_eq!(code(&both), Code::BadArguments);
    // A snapshot draws the board as the normal view does, whichever view the window shows.
    let in_full = board_shot(&place, "deck", "in-full.png");
    assert!(
        differ(&normal, &in_full) < 10,
        "{} pixels differ",
        differ(&normal, &in_full)
    );
    // The deck's own keys still turn its pages in the full view.
    let turned = stand_in(&place, "deck", json!([{"key": "ArrowRight"}]));
    assert_eq!(turned["slide"].as_f64(), Some(1.0), "{turned}");
    // Another board shown while the full view is on shows in it; `--no-full` leaves it.
    assert!(full_of(&["plan"]));
    assert!(!full_of(&["plan", "--no-full"]));
    assert!(!full_of(&["plan"]));

    // The stand-in's F5 brings its board to the front in the full view, and a second F5 leaves it; its Escape leaves
    // it too, and neither key, nor F6, runs one of the deck's bindings or changes its values.
    let before = stand_in(&place, "deck", json!([{"key": "F5"}]));
    assert_eq!(before["slide"].as_f64(), Some(1.0), "{before}");
    assert!(full_of(&["deck"]), "F5 turned the full view on");
    stand_in(&place, "deck", json!([{"key": "F5"}]));
    assert!(!full_of(&["deck"]), "a second F5 turned it off");
    stand_in(&place, "deck", json!([{"key": "F5"}]));
    let after = stand_in(&place, "deck", json!([{"key": "Escape"}, {"key": "F6"}]));
    assert_eq!(after["slide"].as_f64(), Some(1.0), "{after}");
    assert!(!full_of(&["deck"]), "Escape left the full view");
    // An Escape on a board the full view does not show leaves it be.
    assert!(full_of(&["plan", "--full"]));
    stand_in(&place, "deck", json!([{"key": "Escape"}]));
    assert!(
        full_of(&["plan"]),
        "the deck's Escape left the plan's full view"
    );

    // A canvas that renders without a window has no window to tell of, full view or not.
    assert_eq!(
        result(&place.run(&["status"])).get("window"),
        Some(&Value::Null)
    );
    // The board the full view shows goes, and the full view with it.
    assert!(s1(&["board", "remove", "plan"]).is_ok());
    assert!(!full_of(&["deck"]), "the full view ended with its board");
}

/// The session a chord quiz of the agent session `s1` works in (canvas #54): a session of the helper's own.
const QUIZ_SESSION: &str = "s1-quiz";

/// The answer of `request` for the quiz's session, sent with the command line's client.
fn quiz_call(place: &Place, request: Request) -> Value {
    let call = Call::new(Some(Id::new(QUIZ_SESSION).unwrap()), request);
    match client::call(&place.socket(), &call).unwrap().answer {
        Answer::Done(result) => result,
        Answer::Failed(failure) => panic!("failed: {failure:?}"),
    }
}

/// The values of the quiz's board `quiz` now.
fn quiz_state(place: &Place) -> Value {
    quiz_call(
        place,
        Request::StateGet {
            board: Id::new("quiz").unwrap(),
            names: Vec::new(),
        },
    )["state"]
        .clone()
}

/// The stand-in's steps `input` on the quiz's board, and its values after them.
fn quiz_press(place: &Place, input: Value) -> Value {
    quiz_call(
        place,
        Request::StandIn {
            board: Id::new("quiz").unwrap(),
            input: serde_json::from_value(input).unwrap(),
            size: None,
        },
    )["state"]
        .clone()
}

/// The quiz's values once `holds` holds of them, waited for at most 10 seconds, with when they were read.
fn quiz_until(place: &Place, what: &str, holds: impl Fn(&Value) -> bool) -> (Value, Instant) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let state = quiz_state(place);
        if holds(&state) {
            return (state, Instant::now());
        }
        assert!(Instant::now() < until, "{what}: {state}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the value `name` of `state` is the number `number`.
fn is(state: &Value, name: &str, number: u32) -> bool {
    state[name].as_f64() == Some(f64::from(number))
}

/// The quiz's board `quiz` as `board get` answers it.
fn quiz_board(place: &Place) -> Value {
    result(&place.run(&["board", "get", "quiz", "--session", QUIZ_SESSION])).clone()
}

/// The right answer of the question the quiz's board shows, from 1, and a wrong one: the answer whose live `mark`
/// frames it once the screen is answered, whatever was picked, as the right one is framed.
fn quiz_answers(board: &Value) -> (usize, usize) {
    let marks: Vec<(usize, bool)> = board["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| {
            let answer = item["id"].as_str()?.strip_prefix('a')?.parse().ok()?;
            Some((answer, item["live"]["mark"].get("eq").is_some()))
        })
        .collect();
    let right = marks.iter().find(|(_, right)| *right).unwrap().0;
    let wrong = marks.iter().find(|(_, right)| !*right).unwrap().0;
    (right, wrong)
}

/// The kind of the question the quiz's board shows, by its items: `name` with a box, `key` with the key's chords,
/// `find` with neither.
fn quiz_kind(board: &Value) -> &'static str {
    let ids: Vec<&str> = board["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    if ids.contains(&"box") {
        "name"
    } else if ids.contains(&"chords") {
        "key"
    } else {
        "find"
    }
}

/// `canvas guitar quiz` with the words `line`, for the agent session `s1`, as a child process, as an agent runs it in
/// the background: the process, and its lines as they come.
fn quiz_child(
    place: &Place,
    line: &[&str],
) -> (std::process::Child, mpsc::Receiver<(String, Instant)>) {
    let mut words = vec!["guitar", "quiz"];
    words.extend(line);
    words.extend(["--session", "s1"]);
    let mut child = canvas_child(place, &words).spawn().unwrap();
    let lines = answer_lines(child.stdout.take().unwrap());
    (child, lines)
}

/// The quiz's next line, waited for at most 15 seconds.
fn quiz_line(lines: &mpsc::Receiver<(String, Instant)>, what: &str) -> Value {
    quiz_line_at(lines, what).0
}

/// The quiz's next line, waited for at most 15 seconds, with when it came.
fn quiz_line_at(lines: &mpsc::Receiver<(String, Instant)>, what: &str) -> (Value, Instant) {
    let (line, at) = lines
        .recv_timeout(Duration::from_secs(15))
        .unwrap_or_else(|_| panic!("no line of the quiz: {what}"));
    (serde_json::from_str(&line).unwrap(), at)
}

/// Waits until 0.6 seconds after `line`, when the line of a round's end came: its screen holds for 0.5 seconds from
/// when it was shown, just before the line, and Again or Done pressed sooner is passed over.
fn quiz_held(line: Instant) {
    let until = line + Duration::from_millis(600);
    let now = Instant::now();
    if until > now {
        thread::sleep(until - now);
    }
}

/// The exit code of the quiz `child`, which ends within 15 seconds.
fn quiz_exit(child: &mut std::process::Child) -> i32 {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap();
        }
        if Instant::now() >= until {
            // INTENTIONAL: best effort; the panic says what went wrong.
            let _ = child.kill();
            let _ = child.wait();
            panic!("the quiz did not end");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The watches open of the quiz's session, as `status` says, once the canvas has dropped those whose reader has gone:
/// waited for at most 5 seconds to come to `watches`.
fn quiz_watches(place: &Place, watches: u64) -> u64 {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let status = result(&place.run(&["status"])).clone();
        let open = status["listening"]
            .as_array()
            .unwrap()
            .iter()
            .find(|each| each["session"] == QUIZ_SESSION)
            .map_or(0, |each| each["watches"].as_u64().unwrap());
        if open == watches || Instant::now() >= until {
            return open;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn quiz_a_helper_marks_answers_moves_on_by_itself_or_waits_for_next_passes_over_doubles_and_ends_at_done()
 {
    let started = Instant::now();
    let place = Place::new("quiz");
    place.watch(pid(result(&place.run(&["start"]))));
    let (mut quiz, lines) = quiz_child(
        &place,
        &[
            "quiz",
            "C",
            "G",
            "--ask",
            "name",
            "--questions",
            "3",
            "--seed",
            "5",
        ],
    );

    let first = quiz_line(&lines, "the first line");
    assert_eq!(first["ok"], true, "{first}");
    let said = &first["result"];
    assert_eq!(
        (
            &said["board"],
            &said["session"],
            &said["revision"],
            &said["seed"],
            &said["questions"]
        ),
        (
            &json!("quiz"),
            &json!(QUIZ_SESSION),
            &json!(1),
            &json!(5),
            &json!(3)
        ),
        "{first}"
    );
    assert_eq!(said["ask"], json!(["name"]));
    assert_eq!(said["chords"], json!(["C", "G"]));
    assert_eq!(said["idle_minutes"], 30);
    assert_eq!(pid(said), quiz.id());
    assert_eq!(quiz_watches(&place, 1), 1, "the helper's watch");

    // A second quiz in the same session is refused while the first runs, and changes nothing.
    let second = place.run(&["guitar", "quiz", "other", "--session", "s1"]);
    assert_eq!(code(&second), Code::BadArguments);
    let Answer::Failed(refused) = second.answer() else {
        unreachable!()
    };
    assert!(
        refused
            .message
            .contains("a quiz runs in session `s1-quiz` already"),
        "{}",
        refused.message
    );
    assert!(refused.hint.contains("Done"), "{}", refused.hint);
    assert_eq!(
        code(&place.run(&["board", "get", "other", "--session", QUIZ_SESSION])),
        Code::NoSuchBoard
    );

    // 1. Right, by key, and a second key in the same breath, which is passed over: the next question comes by
    // itself after 0.8 seconds.
    assert!(is(&quiz_state(&place), "q", 1));
    let (right, wrong) = quiz_answers(&quiz_board(&place));
    quiz_press(
        &place,
        json!([{"key": format!("Num{right}")}, {"key": format!("Num{wrong}")}]),
    );
    let pressed = Instant::now();
    let (marked, _) = quiz_until(&place, "the first answer marked", |state| {
        is(state, "answered", 1)
    });
    assert!(
        is(&marked, "chose", right as u32) && is(&marked, "score", 1),
        "{marked}"
    );
    let (moved, at) = quiz_until(&place, "the second question", |state| is(state, "q", 2));
    let waited = at - pressed;
    assert!(
        waited >= Duration::from_millis(600) && waited < Duration::from_secs(3),
        "{waited:?}"
    );
    assert!(
        is(&moved, "answered", 1) && is(&moved, "chose", right as u32),
        "the second press answered nothing: {moved}"
    );
    assert_eq!(quiz_board(&place)["revision"], 2, "one patch a question");

    // 2. Wrong, by a click: it waits for Next, past the pause, and Enter goes on.
    let (right, wrong) = quiz_answers(&quiz_board(&place));
    quiz_press(&place, json!([{"click": format!("a{wrong}")}]));
    let (marked, _) = quiz_until(&place, "the second answer marked", |state| {
        is(state, "answered", 2)
    });
    assert!(
        is(&marked, "chose", wrong as u32) && is(&marked, "score", 1),
        "{marked}"
    );
    thread::sleep(Duration::from_millis(1200));
    let waits = quiz_state(&place);
    assert!(is(&waits, "q", 2), "a wrong answer waits for Next: {waits}");
    assert!(right != wrong);
    quiz_press(&place, json!([{"key": "Enter"}]));
    quiz_until(&place, "the third question", |state| is(state, "q", 3));

    // 3. Right, by a double click: the round ends by itself, and its line comes.
    let (right, _) = quiz_answers(&quiz_board(&place));
    quiz_press(
        &place,
        json!([{"click": format!("a{right}")}, {"click": format!("a{right}")}]),
    );
    let (line, line_at) = quiz_line_at(&lines, "the round's line");
    // A Space at once, as a second key for the last answer would be, is passed over: the round's end holds.
    quiz_press(&place, json!([{"key": "Space"}]));
    assert!(is(&quiz_state(&place), "q", 4), "the round's end");
    assert_eq!(
        (&line["round"], &line["right"], &line["of"]),
        (&json!(1), &json!(2), &json!(3)),
        "{line}"
    );
    assert_eq!(line["missed"].as_object().unwrap().len(), 1, "{line}");
    assert!(line["seconds"].as_f64().unwrap() > 1.5, "{line}");
    assert!(
        line["reaction_ms"]["median"].as_f64().unwrap()
            <= line["reaction_ms"]["max"].as_f64().unwrap(),
        "{line}"
    );
    let ids: Vec<Value> = quiz_board(&place)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].clone())
        .collect();
    assert_eq!(
        ids,
        [
            json!("head"),
            json!("summary"),
            json!("again"),
            json!("done")
        ]
    );

    // Again by Space, once the round's end has held: round 2 from a score of 0; then the quiet Done ends the quiz
    // with its summary.
    quiz_held(line_at);
    let held = quiz_state(&place);
    assert!(is(&held, "q", 4), "the score stays: {held}");
    quiz_press(&place, json!([{"key": "Space"}]));
    let (again, _) = quiz_until(&place, "round 2", |state| is(state, "q", 5));
    assert!(is(&again, "score", 0), "{again}");
    quiz_press(&place, json!([{"click": "quit", "link": "done"}]));
    let last = quiz_line(&lines, "the last line");
    assert_eq!(quiz_exit(&mut quiz), 0);
    assert_eq!(
        last,
        json!({"ok": true, "result": {"ended": "done", "rounds": [line], "right": 2, "of": 3,
            "missed": line["missed"]}})
    );
    // The board keeps the totals, says that the quiz has ended, and has no control and no key left that answers.
    let board = quiz_board(&place);
    let ids: Vec<&Value> = board["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["id"])
        .collect();
    assert_eq!(ids, [&json!("head"), &json!("summary")]);
    assert!(
        board.get("keys").is_none() && board.get("state").is_none(),
        "{board}"
    );
    assert_eq!(
        quiz_watches(&place, 0),
        0,
        "the helper has gone, and its watch with it"
    );
    eprintln!(
        "quiz: a round of three, Again and Done in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}

#[test]
fn quiz_a_helper_ends_removed_with_its_board_and_with_a_failure_when_its_canvas_ends() {
    let started = Instant::now();
    let place = Place::new("quiz-end");
    place.watch(pid(result(&place.run(&["start"]))));

    // The agent removes the board: the helper finds it at its next call and ends with its summary, exit code 0.
    let (mut quiz, lines) = quiz_child(&place, &["quiz", "C", "G", "--ask", "name"]);
    assert_eq!(quiz_line(&lines, "the first line")["ok"], true);
    let (right, _) = quiz_answers(&quiz_board(&place));
    quiz_press(&place, json!([{"key": format!("Num{right}")}]));
    assert!(
        place
            .run(&["board", "remove", "quiz", "--session", QUIZ_SESSION])
            .is_ok()
    );
    let last = quiz_line(&lines, "the last line");
    assert_eq!(quiz_exit(&mut quiz), 0);
    assert_eq!(last["ok"], true, "{last}");
    assert_eq!(last["result"]["ended"], "removed", "{last}");
    assert_eq!(last["result"]["rounds"], json!([]), "{last}");
    assert_eq!(
        quiz_watches(&place, 0),
        0,
        "the helper has gone, and its watch with it"
    );

    // The canvas ends: the helper ends with that failure as its last line, and exit code 1.
    let (mut quiz, lines) = quiz_child(&place, &["quiz", "C", "G"]);
    assert_eq!(quiz_line(&lines, "the first line")["ok"], true);
    assert!(place.run(&["stop"]).is_ok());
    let last = quiz_line(&lines, "the last line");
    assert_eq!(quiz_exit(&mut quiz), 1);
    assert_eq!(last["ok"], false, "{last}");
    assert_eq!(last["error"]["code"], "not_running", "{last}");
    eprintln!(
        "quiz: removed, and a canvas that ends, in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}

#[test]
fn quiz_a_helper_finds_its_board_removed_by_its_check_while_a_wrong_answer_waits_and_ends_within_12_seconds()
 {
    let started = Instant::now();
    let place = Place::new("quiz-check");
    place.watch(pid(result(&place.run(&["start"]))));
    let (mut quiz, lines) = quiz_child(&place, &["quiz", "C", "G", "--ask", "name"]);
    assert_eq!(quiz_line(&lines, "the first line")["ok"], true);

    // A wrong answer waits for Next, and the helper makes no call of its own while it waits: only its check, every
    // 10 seconds while it hears nothing, finds the board gone.
    let (_, wrong) = quiz_answers(&quiz_board(&place));
    quiz_press(&place, json!([{"key": format!("Num{wrong}")}]));
    quiz_until(&place, "the wrong answer marked", |state| {
        is(state, "answered", 1)
    });
    let removed = Instant::now();
    assert!(
        place
            .run(&["board", "remove", "quiz", "--session", QUIZ_SESSION])
            .is_ok()
    );
    let (last, at) = quiz_line_at(&lines, "the last line");
    let found = at - removed;
    assert_eq!(quiz_exit(&mut quiz), 0);
    assert!(found < Duration::from_secs(12), "found after {found:?}");
    assert_eq!(last["ok"], true, "{last}");
    let summary = &last["result"];
    assert_eq!(
        (
            &summary["ended"],
            &summary["rounds"],
            &summary["right"],
            &summary["of"]
        ),
        (&json!("removed"), &json!([]), &json!(0), &json!(1)),
        "{last}"
    );
    assert_eq!(summary["missed"].as_object().unwrap().len(), 1, "{last}");
    assert_eq!(
        quiz_watches(&place, 0),
        0,
        "the helper has gone, and its watch with it"
    );
    eprintln!(
        "quiz: the board removed while a wrong answer waits, found after {:.1} s; the test took {:.1} s",
        found.as_secs_f64(),
        started.elapsed().as_secs_f64()
    );
}

#[test]
fn lag_from_a_stand_in_answer_to_the_quiz_helpers_mark_is_held_under_50_ms_at_the_median_of_20() {
    let started = Instant::now();
    let place = Place::new("lag-quiz");
    place.watch(pid(result(&place.run(&["start"]))));
    let (mut quiz, lines) = quiz_child(
        &place,
        &[
            "quiz",
            "C",
            "G",
            "Am",
            "Em",
            "--questions",
            "2",
            "--seed",
            "3",
        ],
    );
    assert_eq!(quiz_line(&lines, "the first line")["ok"], true);

    // Rounds of two questions, each answered wrong and moved on from at once, with no pause: each round's line gives
    // the median and the most of its two reactions, from the press's event to the canvas's answer to the call that
    // marked it, and so both, the other twice the median less the most. Two a round halve the waits for the round's
    // end to hold before Again.
    let rounds = LAG_RUNS / 2;
    let mut figures = Vec::new();
    for round in 1..=rounds {
        let first = u32::try_from(round * 3 - 2).unwrap();
        for screen in [first, first + 1] {
            quiz_until(&place, "the round's question", |state| {
                is(state, "q", screen)
            });
            let (_, wrong) = quiz_answers(&quiz_board(&place));
            quiz_press(
                &place,
                json!([{"key": format!("Num{wrong}")}, {"key": "Enter"}]),
            );
        }
        let (line, line_at) = quiz_line_at(&lines, "a round's line");
        assert_eq!(
            (&line["round"], &line["right"], &line["of"]),
            (&json!(round), &json!(0), &json!(2)),
            "{line}"
        );
        let median = line["reaction_ms"]["median"].as_f64().unwrap();
        let most = line["reaction_ms"]["max"].as_f64().unwrap();
        assert!(median <= most, "{line}");
        for reaction in [most, (2.0 * median - most).max(0.0)] {
            figures.push(Duration::from_secs_f64(reaction / 1000.0));
        }
        quiz_held(line_at);
        quiz_press(&place, json!([{"key": "Enter"}]));
    }
    let next = u32::try_from(rounds * 3 + 1).unwrap();
    quiz_until(&place, "the round after", |state| is(state, "q", next));
    quiz_press(&place, json!([{"click": "quit", "link": "done"}]));
    let last = quiz_line(&lines, "the last line");
    assert_eq!(quiz_exit(&mut quiz), 0);
    assert_eq!(figures.len(), LAG_RUNS);
    assert_eq!(last["result"]["rounds"].as_array().unwrap().len(), rounds);
    assert_eq!(
        (&last["result"]["right"], &last["result"]["of"]),
        (&json!(0), &json!(20))
    );
    eprintln!(
        "quiz: 10 rounds of two questions in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    hold_lag(
        "lag_from_a_stand_in_answer_to_the_quiz_helpers_mark",
        "from a stand-in answer to the quiz helper's mark",
        &figures,
        PRESS_TO_LINE_BOUND,
    );
}

/// The bytes of the files under `dir`, and how many there are.
fn bytes_under(dir: &Path) -> (u64, usize) {
    let mut total = (0, 0);
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            let (bytes, files) = bytes_under(&entry.path());
            total = (total.0 + bytes, total.1 + files);
        } else if kind.is_file() {
            total = (total.0 + entry.metadata().unwrap().len(), total.1 + 1);
        }
    }
    total
}

#[test]
fn quiz_pictures_of_each_kind_of_question_before_and_after_an_answer_and_of_a_rounds_end_and_a_round_of_tens_cost()
 {
    let started = Instant::now();
    let place = Place::rendering("quiz-shots");
    place.watch(pid(result(&place.run(&["start"]))));
    let store_before = bytes_under(&place.store());
    let (mut quiz, lines) = quiz_child(
        &place,
        &[
            "quiz", "C", "G", "D", "Am", "Em", "--key", "D", "--seed", "1",
        ],
    );
    assert_eq!(
        quiz_line(&lines, "the first line")["result"]["ask"],
        json!(["name", "find", "key"])
    );
    let export = std::env::var_os("CANVAS_EXPORT").map(PathBuf::from);
    let shoot = |name: &str| {
        let path = place.dir.join(format!("{name}.png"));
        let shot = place.run(&[
            "snapshot",
            "quiz",
            "--out",
            path.to_str().unwrap(),
            "--session",
            QUIZ_SESSION,
        ]);
        assert!(shot.is_ok(), "{name}: {:?}", shot.answer());
        let picture = image::open(&path).unwrap().to_rgb8();
        if let Some(dir) = &export {
            fs::create_dir_all(dir).unwrap();
            picture.save(dir.join(format!("{name}.png"))).unwrap();
        }
        picture
    };

    // A round of ten: the first question of each kind drawn before its answer and after a wrong one, the others
    // answered at once; each moved on from with Enter.
    let mut shot = Vec::new();
    for question in 1..=10 {
        quiz_until(&place, "the next question", |state| {
            is(state, "q", question)
        });
        let board = quiz_board(&place);
        let kind = quiz_kind(&board);
        let (_, wrong) = quiz_answers(&board);
        if shot.contains(&kind) {
            quiz_press(
                &place,
                json!([{"key": format!("Num{wrong}")}, {"key": "Enter"}]),
            );
            continue;
        }
        shot.push(kind);
        let before = shoot(&format!("quiz-{kind}"));
        quiz_press(&place, json!([{"key": format!("Num{wrong}")}]));
        quiz_until(&place, "the answer marked", |state| {
            is(state, "answered", question)
        });
        let after = shoot(&format!("quiz-{kind}-answered"));
        assert_ne!(before, after, "{kind}: the marks show");
        quiz_press(&place, json!([{"key": "Enter"}]));
    }
    let (line, line_at) = quiz_line_at(&lines, "the round's line");
    assert_eq!(
        (&line["of"], &line["right"]),
        (&json!(10), &json!(0)),
        "{line}"
    );
    let round_end = shoot("quiz-round-end");
    let board = quiz_board(&place);
    let store_after = bytes_under(&place.store());
    let revisions = bytes_under(
        &place
            .dir
            .join("data")
            .join("symbios-canvas")
            .join("boards")
            .join(QUIZ_SESSION),
    );
    eprintln!(
        "quiz: a round of ten took {} revisions; the store grew by {} bytes in {} files, to {} bytes; the board's \
         directory holds {} bytes in {} files",
        board["revision"],
        store_after.0 - store_before.0,
        store_after.1 - store_before.1,
        store_after.0,
        revisions.0,
        revisions.1
    );
    assert_eq!(
        board["revision"], 11,
        "the apply, nine patches of a question, and the round's end"
    );
    shot.sort_unstable();
    assert_eq!(shot, ["find", "key", "name"], "each kind came in the round");

    quiz_held(line_at);
    quiz_press(&place, json!([{"click": "done"}]));
    assert_eq!(
        quiz_line(&lines, "the last line")["result"]["ended"],
        "done"
    );
    assert_eq!(quiz_exit(&mut quiz), 0);
    let ended = shoot("quiz-ended");
    assert_ne!(ended, round_end);
    eprintln!("quiz: pictures in {:.1} s", started.elapsed().as_secs_f64());
}

/// What `board get` says of session `s1`'s board `board`'s sound (canvas #30).
fn board_sound(place: &Place, board: &str) -> Value {
    result(&place.run(&["board", "get", board, "--session", "s1"]))["sound"].clone()
}

/// What `board get` says of session `s1`'s board `board`'s sound once `holds` takes it, read every 10 ms for at most
/// 3 seconds, with how long it took to come.
fn board_sound_until(
    place: &Place,
    board: &str,
    holds: impl Fn(&Value) -> bool,
) -> (Value, Duration) {
    let began = Instant::now();
    loop {
        let sound = board_sound(place, board);
        if holds(&sound) || began.elapsed() > Duration::from_secs(3) {
            return (sound, began.elapsed());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// A WAV written by hand: its RIFF header, then `frames` frames of 16-bit PCM in one channel at `rate`, a quiet saw.
fn wav_file(rate: u32, frames: u32) -> Vec<u8> {
    let data = frames * 2;
    let mut file = b"RIFF".to_vec();
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    for field in [
        16u32.to_le_bytes().as_slice(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
    ] {
        file.extend_from_slice(field);
    }
    file.extend_from_slice(&rate.to_le_bytes());
    file.extend_from_slice(&(rate * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for at in 0..frames {
        file.extend_from_slice(&(i16::try_from(at % 64).unwrap() * 16).to_le_bytes());
    }
    file
}

#[test]
fn a_sound_plays_only_once_the_person_allowed_it_on_its_board_and_a_restart_forgets_that() {
    let place = Place::new("sound");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let document = place.dir.join("chime.json");
    fs::write(
        &document,
        json!({"title": "Chime", "items": [
            {"id": "chime", "content": {"kind": "sound", "label": "Chime",
                                        "tone": {"shape": "sine", "hz": 880, "secs": 0.2}}}
        ], "clocks": {"bell": {"tempo": 60, "cues": [
            {"every": 8, "do": [{"sound": "chime", "transport": "play"}]}
        ]}}})
        .to_string(),
    )
    .unwrap();
    let applied = s1(&[
        "board",
        "apply",
        "chime",
        "--file",
        document.to_str().unwrap(),
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    assert_eq!(
        result(&place.run(&["status"]))["sound"],
        json!({"device": "silent", "settings": "board by board",
               "chimes": {"on": [], "played": 0, "passed_over": 0}}),
        "a canvas started for tests opens no device, and no chime is on without the person"
    );
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": false, "sounding": []})
    );
    let nothing_asked = stand_in_fails(&place, "chime", json!([{"allow": "sound"}]));
    assert_eq!(nothing_asked.code, Code::BadRequest);
    assert!(
        nothing_asked.message.contains("is not shown"),
        "{}",
        nothing_asked.message
    );

    // A clock's cue plays it before the person allowed sound: nothing sounds, and the board asks them.
    assert!(s1(&["clock", "chime", "bell", "play"]).is_ok());
    assert!(s1(&["clock", "chime", "bell", "pause"]).is_ok());
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": false, "sounding": []})
    );

    // The stand-in's press of its button plays it, and allows sound on the board: the line goes.
    stand_in(&place, "chime", json!([{"click": "chime"}]));
    let pressed = Instant::now();
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": true, "sounding": ["chime"]})
    );
    let answered = stand_in_fails(&place, "chime", json!([{"allow": "sound"}]));
    assert!(
        answered.message.contains("is not shown"),
        "{}",
        answered.message
    );
    let (ended, _) = board_sound_until(&place, "chime", |sound| sound["sounding"] == json!([]));
    let lasted = pressed.elapsed();
    assert_eq!(
        ended,
        json!({"allowed": true, "sounding": []}),
        "it ends at its time"
    );
    eprintln!(
        "a tone of 0.2 s ended {:.0} ms after the press's answer",
        lasted.as_secs_f64() * 1000.0
    );
    assert!(
        lasted > Duration::from_millis(100) && lasted < Duration::from_secs(1),
        "{lasted:?}"
    );

    // Now a cue plays it.
    assert!(s1(&["clock", "chime", "bell", "seek", "0"]).is_ok());
    assert!(s1(&["clock", "chime", "bell", "play"]).is_ok());
    let (cued, _) = board_sound_until(&place, "chime", |sound| {
        sound["sounding"] == json!(["chime"])
    });
    assert!(s1(&["clock", "chime", "bell", "pause"]).is_ok());
    assert_eq!(cued, json!({"allowed": true, "sounding": ["chime"]}));

    // A restart forgets the consent: the cue is refused again, until the stand-in presses "Allow sound here".
    assert!(place.run(&["stop"]).is_ok());
    assert!(ends(first), "the first canvas ended");
    let second = pid(result(&place.run(&["start"])));
    place.watch(second);
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": false, "sounding": []})
    );
    assert!(s1(&["clock", "chime", "bell", "seek", "0"]).is_ok());
    assert!(s1(&["clock", "chime", "bell", "play"]).is_ok());
    assert!(s1(&["clock", "chime", "bell", "pause"]).is_ok());
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": false, "sounding": []})
    );
    stand_in(&place, "chime", json!([{"allow": "sound"}]));
    assert_eq!(
        board_sound(&place, "chime"),
        json!({"allowed": true, "sounding": []})
    );
    let events = result(&s1(&["events", "--since", "0"]))["events"].clone();
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["kind"] != "send"),
        "a sound is no event: {events}"
    );
}

/// A play the silent output was asked for: what it plays, whether it was placed ahead at a beat, and when it starts, in
/// seconds since the output was made.
type Play = (String, bool, f64);

/// The plays the silent output of the canvas of `place` was asked for, as its log says them, oldest first.
fn silent_plays(place: &Place) -> Vec<Play> {
    let log = fs::read_to_string(place.state().join("canvas.log")).unwrap_or_default();
    log.lines()
        .filter_map(|line| {
            let said = &line[line.find("silent output: ")? + "silent output: ".len()..];
            let (what, placed, at) = if let Some((what, at)) = said.split_once(", placed at ") {
                (what, true, at)
            } else {
                let (what, at) = said.split_once(", played at once at ")?;
                (what, false, at)
            };
            Some((
                what.to_owned(),
                placed,
                at.trim_end_matches(" s").parse().ok()?,
            ))
        })
        .collect()
}

/// A synth's note (canvas #65): the stand-in's press of its button plays it at once as the board's values ask for it;
/// a value it names changes, and the next press plays the note baked again; and a clock's cue places it on its beats.
#[cfg(feature = "audio")]
#[test]
fn a_synths_note_plays_from_a_press_and_on_a_clocks_beats_and_a_value_it_names_bakes_it_again() {
    let place = Place::new("synth");
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let patch = json!({"seed": 1, "graph": {"nodes": [
        {"id": 0, "kind": {"kind": "Sine", "freq_hz": 440.0, "amplitude": 0.5}}], "output": 0}});
    let document = place.dir.join("synth.json");
    fs::write(
        &document,
        json!({"title": "Synth", "state": {"pitch": 60}, "items": [
            {"id": "note", "content": {"kind": "sound", "label": "A",
                "synth": {"patch": patch, "note": "pitch", "secs": 0.1}}}
        ], "clocks": {"beat": {"tempo": 240, "cues": [
            {"every": 1, "do": [{"sound": "note", "transport": "play"}]}
        ]}}})
        .to_string(),
    )
    .unwrap();
    let applied = s1(&[
        "board",
        "apply",
        "synth",
        "--file",
        document.to_str().unwrap(),
    ]);
    assert_eq!(result(&applied)["revision"], 1, "{:?}", applied.answer());
    let got = result(&s1(&["board", "get", "synth"])).clone();
    let held = &got["items"][0]["content"];
    assert_eq!(held["secs"], json!(0.1), "{held}");
    assert_eq!(held["synth"]["note"], "pitch", "{held}");
    // The log is written off the frame: each wait is for the plays it expects to reach it.
    let plays_until = |enough: &dyn Fn(&[Play]) -> bool| {
        let until = Instant::now() + Duration::from_secs(10);
        let mut plays = silent_plays(&place);
        while !enough(&plays) && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
            plays = silent_plays(&place);
        }
        plays
    };

    // The stand-in's press of its button plays it at once, at the pitch the board's value asks for.
    stand_in(&place, "synth", json!([{"click": "note"}]));
    let plays = plays_until(&|plays| !plays.is_empty());
    assert!(
        plays[0].0.starts_with("the synth's note `synth-") && !plays[0].1,
        "{plays:?}"
    );
    // The value it names changes: the next press plays the note baked again.
    assert!(s1(&["state", "set", "synth", "pitch=72"]).is_ok());
    thread::sleep(Duration::from_millis(200));
    stand_in(&place, "synth", json!([{"click": "note"}]));
    let plays = plays_until(&|plays| plays.len() >= 2);
    assert!(!plays[1].1, "{plays:?}");
    assert_ne!(plays[1].0, plays[0].0, "baked again at the new pitch");

    // The clock's cue places it on each beat, as the values ask for it now.
    assert!(s1(&["clock", "synth", "beat", "play"]).is_ok());
    let plays = plays_until(&|plays| plays.iter().filter(|(_, placed, _)| *placed).count() >= 2);
    assert!(s1(&["clock", "synth", "beat", "pause"]).is_ok());
    eprintln!("the plays: {plays:?}");
    let placed: Vec<_> = plays.iter().filter(|(_, placed, _)| *placed).collect();
    assert!(placed.len() >= 2, "{plays:?}");
    assert!(
        placed.iter().all(|(what, _, _)| *what == plays[1].0),
        "the cues play the note as the values ask: {plays:?}"
    );
}

#[test]
fn a_metronome_started_by_the_press_of_start_clicks_once_at_once_and_places_every_beat_after_at_its_instant()
 {
    let place = Place::new("metronome");
    let began = Instant::now();
    place.watch(pid(result(&place.run(&["start"]))));
    let written = place.run(&["guitar", "metronome", "--tempo", "208", "--session", "s1"]);
    let added = result(&written);
    assert_eq!(
        (
            &added["board"],
            &added["tempo"],
            &added["beats"],
            &added["clock"]
        ),
        (&json!("metronome"), &json!(208), &json!(4), &json!("beat"))
    );
    assert!(
        added["sound"]
            .as_str()
            .unwrap()
            .contains("when the person presses Start"),
        "{added}"
    );
    assert_eq!(
        board_sound(&place, "metronome"),
        json!({"allowed": false, "sounding": []})
    );

    // The stand-in's press of Start allows sound, plays the first click at once and starts the clock; Stop shows.
    stand_in(&place, "metronome", json!([{"click": "start"}]));
    assert_eq!(board_sound(&place, "metronome")["allowed"], true);
    thread::sleep(Duration::from_millis(2_400));
    stand_in(&place, "metronome", json!([{"click": "stop"}]));
    let stopped = Instant::now();
    let shown = stand_in_fails(&place, "metronome", json!([{"click": "stop"}]));
    assert!(shown.message.contains("is not drawn"), "{}", shown.message);

    // Eight beats or so passed at 208 beats a minute, a beat every 0.288 s. The log is written off the frame: wait for
    // the last of them to reach it.
    let beat = 60.0 / 208.0;
    let mut plays = silent_plays(&place);
    while plays.iter().filter(|(_, placed, _)| *placed).count() < 7
        && stopped.elapsed() < Duration::from_secs(3)
    {
        thread::sleep(Duration::from_millis(20));
        plays = silent_plays(&place);
    }
    let at_once: Vec<_> = plays.iter().filter(|(_, placed, _)| !placed).collect();
    let placed: Vec<_> = plays.iter().filter(|(_, placed, _)| *placed).collect();
    eprintln!(
        "the press's click and {} clicks placed after it, at {:?} s",
        placed.len(),
        placed.iter().map(|(_, _, at)| *at).collect::<Vec<_>>()
    );
    assert_eq!(
        at_once.len(),
        1,
        "the press's click alone plays at once: {plays:?}"
    );
    assert!(at_once[0].0.contains("3000 Hz"), "the accent: {plays:?}");
    assert!(placed.len() >= 7, "{plays:?}");
    // The first beat is the press's click, not placed again: the first placed is the second beat, a beat after it,
    // to the nanosecond the log writes, as the silent output records the engine's own instant for the press's click,
    // the one its clock starts from, whatever the load on the machine.
    let first = placed[0].2;
    let after_press = first - at_once[0].2;
    assert!(
        (after_press - beat).abs() < 2e-6,
        "{after_press} s after the press"
    );
    // Each beat after is placed at its instant, to the nanosecond the log writes, the bar's first the accent.
    let mut worst: f64 = 0.0;
    for (k, (what, _, at)) in placed.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let due = first + k as f64 * beat;
        worst = worst.max((at - due).abs());
        assert_eq!(
            what.contains("3000 Hz"),
            k % 4 == 3,
            "beat {}: {what}",
            k + 2
        );
    }
    eprintln!(
        "every placed click within {:.0} ns of its beat; the test took {:.1} s",
        worst * 1e9,
        began.elapsed().as_secs_f64()
    );
    assert!(worst < 2e-6, "{worst} s from the beat");
}

#[test]
fn the_chimes_the_settings_file_turns_on_play_for_an_agents_new_board_and_line_and_status_counts_them()
 {
    let place = Place::new("chimes");
    // The canvas's own settings file, in this place (canvas #31): `board` and `chat` on, and a kind it does not know.
    let settings = place.dir.join("config").join("symbios-canvas");
    fs::create_dir_all(&settings).unwrap();
    fs::write(
        settings.join("settings.json"),
        json!({"chimes": ["board", "chat", "bell"]}).to_string(),
    )
    .unwrap();
    place.watch(pid(result(&place.run(&["start"]))));
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };

    // A new board chimes; the second, within two seconds of it, is passed over. Each chime rings within its call, so
    // the time from the first call's start to the second's end is the most there can be between them, and from the
    // first's end to the second's start the least: on a machine too busy to make the second board within two seconds,
    // both play, and the test says how long it took rather than fail.
    let first = Instant::now();
    assert_eq!(
        result(&s1(&["board", "new", "plan", "--title", "Plan"]))["created"],
        true
    );
    let between = Instant::now();
    assert!(s1(&["chat", "talk"]).is_ok());
    let (most, least) = (first.elapsed(), between.elapsed());
    let folded = if most < Duration::from_secs(2) {
        true
    } else if least >= Duration::from_secs(2) {
        false
    } else {
        // Between the two, only the canvas knows; its count says which, and the rest must agree with it.
        result(&place.run(&["status"]))["sound"]["chimes"]["passed_over"] == 1
    };
    eprintln!("the two boards' calls took {most:?} in all; folded: {folded}");
    // A line two seconds later chimes; a show, a kind that is off, does nothing and counts for nothing.
    thread::sleep(Duration::from_millis(2_200));
    let said = place.run_with_input(&["say", "talk", "--stdin", "--session", "s1"], b"Ready?");
    assert!(said.is_ok(), "{:?}", said.answer());
    assert!(s1(&["board", "show", "plan"]).is_ok());
    let (played, passed_over) = if folded { (2, 1) } else { (3, 0) };
    assert_eq!(
        result(&place.run(&["status"]))["sound"],
        json!({"device": "silent", "settings": "board by board",
               "chimes": {"on": ["board", "chat"], "played": played, "passed_over": passed_over}})
    );

    // The silent output recorded each with its notes; the log is written off the frame, so wait for the second.
    let chimes = |place: &Place| -> Vec<(String, bool, f64)> {
        silent_plays(place)
            .into_iter()
            .filter(|(what, _, _)| what.starts_with("the chime"))
            .collect()
    };
    let waited = Instant::now();
    let mut heard = chimes(&place);
    while heard.len() < played && waited.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
        heard = chimes(&place);
    }
    eprintln!("the silent output recorded: {heard:?}");
    let what: Vec<&str> = heard.iter().map(|(what, _, _)| what.as_str()).collect();
    let board = "the chime `board`, sines of 659.255 Hz, 880 Hz, each 0.09 s, 0.03 s apart";
    let chat = "the chime `chat`, sines of 880 Hz, each 0.09 s, 0.03 s apart";
    if folded {
        assert_eq!(what, [board, chat]);
    } else {
        assert_eq!(what, [board, board, chat]);
    }
    assert!(heard.iter().all(|(_, placed, _)| !placed), "played at once");
    assert!(
        heard.windows(2).all(|pair| pair[1].2 - pair[0].2 >= 2.0),
        "{heard:?}"
    );
    // No board's sound, and no consent asked or given.
    let board = result(&s1(&["board", "get", "talk"])).clone();
    assert_eq!(board.get("sound"), None, "{board}");
    let log = fs::read_to_string(place.state().join("canvas.log")).unwrap();
    assert!(
        log.contains("the chime \"bell\", which the canvas does not know"),
        "the log says the kind it passes over"
    );
}

#[test]
fn item_put_keeps_a_wav_or_an_ogg_with_its_facts_and_a_document_plays_only_the_sounds_it_has() {
    let place = Place::new("sound-files");
    let first = pid(result(&place.run(&["start"])));
    place.watch(first);
    let s1 = |line: &[&str]| {
        let mut line = line.to_vec();
        line.extend(["--session", "s1"]);
        place.run(&line)
    };
    let wav = place.dir.join("bell.wav");
    fs::write(&wav, wav_file(8000, 2000)).unwrap();
    // Made with `sox -n -r 22050 -c 1 tone.ogg synth 0.5 sine 440`.
    let ogg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone-440hz-0.5s.ogg");
    let junk = place.dir.join("junk.wav");
    fs::write(&junk, b"RIFF....WAVE but no chunks").unwrap();
    // A WAV whose header says 8000 samples a second, with a second `fmt ` of rate 0 hidden in its `fact` chunk, which
    // its decoder reads in place of the first.
    let hidden = place.dir.join("hidden.wav");
    let plain = wav_file(8000, 2000);
    let mut fmt = b"fmt ".to_vec();
    for field in [
        16u32.to_le_bytes().as_slice(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &0u32.to_le_bytes(),
    ] {
        fmt.extend_from_slice(field);
    }
    for field in [
        0u32.to_le_bytes().as_slice(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
    ] {
        fmt.extend_from_slice(field);
    }
    let mut file = plain[..36].to_vec();
    file.extend_from_slice(b"fact");
    file.extend_from_slice(&u32::try_from(4 + fmt.len()).unwrap().to_le_bytes());
    file.extend_from_slice(&2000u32.to_le_bytes());
    file.extend_from_slice(&fmt);
    file.extend_from_slice(&plain[36..]);
    fs::write(&hidden, file).unwrap();
    let document = place.dir.join("board.json");
    fs::write(&document, json!({"title": "Plan"}).to_string()).unwrap();
    assert!(
        s1(&[
            "board",
            "apply",
            "plan",
            "--file",
            document.to_str().unwrap()
        ])
        .is_ok()
    );

    let put_wav = s1(&[
        "item",
        "put",
        "plan",
        "bell",
        "--kind",
        "sound",
        "--file",
        wav.to_str().unwrap(),
    ]);
    let put_ogg = s1(&[
        "item",
        "put",
        "plan",
        "tone",
        "--kind",
        "sound",
        "--file",
        ogg.to_str().unwrap(),
    ]);
    let put_junk = s1(&[
        "item",
        "put",
        "plan",
        "junk",
        "--kind",
        "sound",
        "--file",
        junk.to_str().unwrap(),
    ]);
    assert!(put_wav.is_ok(), "{:?}", put_wav.answer());
    assert!(put_ogg.is_ok(), "{:?}", put_ogg.answer());
    assert_eq!(code(&put_junk), Code::BadContent);
    let put_hidden = s1(&[
        "item",
        "put",
        "plan",
        "hidden",
        "--kind",
        "sound",
        "--file",
        hidden.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&put_hidden),
        Code::BadContent,
        "{:?}",
        put_hidden.answer()
    );
    assert!(
        format!("{:?}", put_hidden.answer()).contains("its decoder failed"),
        "{:?}",
        put_hidden.answer()
    );
    let board = result(&s1(&["board", "get", "plan"])).clone();
    let bell = &board["items"][0]["content"];
    let tone = &board["items"][1]["content"];
    assert_eq!(
        (
            &bell["kind"],
            &bell["format"],
            &bell["rate"],
            &bell["channels"]
        ),
        (&json!("sound"), &json!("wav"), &json!(8000), &json!(1)),
        "{bell}"
    );
    assert!(
        (bell["secs"].as_f64().unwrap() - 0.25).abs() < 1e-9,
        "{bell}"
    );
    assert_eq!(
        (&tone["format"], &tone["rate"]),
        (&json!("ogg"), &json!(22_050)),
        "{tone}"
    );
    assert!(
        (tone["secs"].as_f64().unwrap() - 0.5).abs() < 0.01,
        "{tone}"
    );
    assert_eq!(board["sound"], json!({"allowed": false, "sounding": []}));

    // A document names its sound's file as an image's, with the sound's own fields beside it; a `sound` action names
    // a sound of the document, and nothing else.
    let wrong = json!({"items": [
        {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"sound": "bell", "transport": "play"}]},
        {"id": "bell", "content": {"kind": "text", "text": "no sound"}}
    ]});
    fs::write(&document, wrong.to_string()).unwrap();
    let refused = s1(&[
        "board",
        "apply",
        "plan",
        "--file",
        document.to_str().unwrap(),
    ]);
    assert_eq!(code(&refused), Code::BadDocument);
    let good = json!({"items": [
        {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"sound": "bell", "transport": "toggle"}]},
        {"id": "bell", "content": {"kind": "sound", "file": wav.to_str().unwrap(), "label": "Bell", "loop": true}}
    ]});
    fs::write(&document, good.to_string()).unwrap();
    let applied = s1(&[
        "board",
        "apply",
        "plan",
        "--file",
        document.to_str().unwrap(),
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let bell = result(&s1(&["board", "get", "plan"]))["items"][1]["content"].clone();
    assert_eq!(
        (&bell["label"], &bell["loop"]),
        (&json!("Bell"), &json!(true)),
        "{bell}"
    );

    // A button whose `do` plays the sound allows it as the item's own button does; one that loops plays until it is
    // stopped.
    stand_in(&place, "plan", json!([{"click": "go"}]));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        board_sound(&place, "plan"),
        json!({"allowed": true, "sounding": ["bell"]})
    );
    stand_in(&place, "plan", json!([{"click": "bell"}]));
    assert_eq!(
        board_sound(&place, "plan"),
        json!({"allowed": true, "sounding": []})
    );
    // A sound item that the button's `do` names is not taken away; once nothing names it, it is. A board that holds no
    // sound says nothing of it.
    let named = s1(&["item", "remove", "plan", "bell"]);
    assert_eq!(code(&named), Code::BadDocument);
    assert!(
        format!("{:?}", named.answer()).contains("the item `go`"),
        "{:?}",
        named.answer()
    );
    assert!(s1(&["item", "remove", "plan", "go"]).is_ok());
    assert!(s1(&["item", "remove", "plan", "bell"]).is_ok());
    assert_eq!(board_sound(&place, "plan"), Value::Null);
}

/// `canvas export` (canvas #57): a deck of `canvas slides` exports a PNG a page, each page drawn alone and whole, as
/// the full view draws it with every build shown, and a PDF of them; an animation exports a frame a step, each with its
/// clock where that time puts it, the board the person sees left where it was.
#[test]
fn a_deck_exports_each_page_whole_and_a_pdf_and_an_animation_a_frame_for_each_step_of_its_clock() {
    let place = Place::rendering("export");
    place.watch(pid(result(&place.run(&["start"]))));
    let file = |name: &str| place.dir.join(name);
    let path = |name: &str| file(name).to_str().unwrap().to_owned();
    fs::write(
        file("talk.md"),
        "# One\n\nThe first page.\n\n---\n\n## Two\n\n- shown at once\n\n. . .\n\n- shown at the next step\n",
    )
    .unwrap();
    let made = result(&place.run(&[
        "slides",
        "talk",
        "--file",
        &path("talk.md"),
        "--session",
        "s1",
    ]))
    .clone();
    assert_eq!(made["pages"].as_array().unwrap().len(), 2, "{made}");

    let exported = place.run(&[
        "export",
        "talk",
        "--pages",
        "--out",
        &path("pages"),
        "--pdf",
        &path("talk.pdf"),
        "--size",
        "640x360",
        "--session",
        "s1",
    ]);
    let answer = result(&exported);
    assert_eq!(answer["files"]["count"], 2, "{answer}");
    assert_eq!(answer["size"], json!([640, 360]), "{answer}");
    assert!(
        fs::read(file("talk.pdf"))
            .unwrap()
            .starts_with(b"%PDF-1.4\n")
    );
    let second = picture(&file("pages/page-002.png"), 640, 360);
    let look = |name: &str, slide: &str| {
        let taken = place.run(&[
            "snapshot",
            "talk",
            "--full",
            "--size",
            "640x360",
            "--state",
            &format!("slide={slide}"),
            "--out",
            &path(name),
            "--session",
            "s1",
        ]);
        assert!(taken.is_ok(), "{taken:?}");
        picture(&file(name), 640, 360)
    };
    // The page whole, its build shown, as the person sees it at its last step; not at its start.
    assert_eq!(second, look("built.png", "1.015625"));
    assert_ne!(second, look("start.png", "1"));
    // The page alone fills the picture to its corners, in the page's fill: no heading, no buttons, no letterbox.
    let fill = *second.get_pixel(320, 350);
    for (x, y) in [(0, 0), (639, 0), (0, 359), (639, 359)] {
        assert_eq!(*second.get_pixel(x, y), fill, "({x}, {y})");
    }
    // The person's place on the deck is where it was.
    let state = result(&place.run(&["state", "get", "talk", "--session", "s1"])).clone();
    assert_eq!(state["state"]["slide"], 0, "{state}");

    let orbit = json!({
        "title": "Orbit",
        "clocks": {"spin": {"tempo": 60, "loop": [0, 10]}},
        "items": [{"id": "stage", "content": {"kind": "draw", "view": [0, 0, 320, 180], "shapes": [
            {"id": "dot", "group": [{"circle": [20, 90, 12], "fill": "teal"}]}
        ]}}],
        "tracks": [{"clock": "spin", "item": "stage", "shape": "dot", "property": "move",
            "keys": [[0, [0, 0]], [10, [280, 0]]]}]
    });
    fs::write(file("orbit.json"), orbit.to_string()).unwrap();
    assert!(
        place
            .run(&[
                "board",
                "apply",
                "orbit",
                "--file",
                &path("orbit.json"),
                "--session",
                "s1"
            ])
            .is_ok()
    );
    let exported = place.run(&[
        "export",
        "orbit",
        "--frames",
        "2",
        "--to",
        "2",
        "--item",
        "stage",
        "--size",
        "320x180",
        "--out",
        &path("frames"),
        "--session",
        "s1",
    ]);
    let answer = result(&exported);
    assert_eq!(answer["frames"], 4, "{answer}");
    assert_eq!(answer["beats"], json!([0.0, 1.5]), "{answer}");
    let frames: Vec<image::RgbImage> = (1..=4)
        .map(|frame| picture(&file(&format!("frames/frame-0000{frame}.png")), 320, 180))
        .collect();
    assert_ne!(frames[0], frames[2]);
    // The third frame, a second in, is the board with its clock at beat 1, at 60 beats a minute.
    let taken = place.run(&[
        "snapshot",
        "orbit",
        "--item",
        "stage",
        "--size",
        "320x180",
        "--at",
        "spin=1",
        "--out",
        &path("at-1.png"),
        "--session",
        "s1",
    ]);
    assert!(taken.is_ok(), "{taken:?}");
    assert_eq!(frames[2], picture(&file("at-1.png"), 320, 180));
}

#[test]
fn a_picture_handed_over_on_a_board_is_an_event_that_names_it_and_the_agent_reads_it_back() {
    // The collector passes a second after the start and every second, with a second of grace (canvas #81).
    let place = Place::new("handed");
    let mut vars = place.vars();
    vars.push(("CANVAS_COLLECT_SECS", "1".into()));
    let started = run(&["start".to_owned()], &Env::new(vars, None));
    place.watch(pid(result(&started)));
    let document = place.dir.join("review.json");
    fs::write(
        &document,
        json!({"title": "Review", "items": [
            {"id": "notes", "content": {"kind": "text", "text": "Hand me the picture."}}
        ]})
        .to_string(),
    )
    .unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "review",
        "--file",
        document.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert!(applied.is_ok(), "{:?}", applied.answer());
    let picture = png(4, 3);
    let words = "Less shine, please.";
    let hash = put_content(&place, picture.clone());
    let said = put_content(&place, words.as_bytes().to_vec());
    let nothing = put_content(&place, b"named by nothing".to_vec());

    // The stand-in hands over, in the person's place, what the store holds: no request makes the canvas read a file.
    stand_in(
        &place,
        "review",
        json!([
            {"hand": hash, "what": "image", "on": "notes"},
            {"hand": hash, "what": "file", "name": "photo.png"},
            {"hand": said, "what": "text"}
        ]),
    );
    let never = ContentHash::of(b"never put");
    let lacking = stand_in_fails(&place, "review", json!([{"hand": never, "what": "text"}]));
    let nowhere = stand_in_fails(
        &place,
        "review",
        json!([{"hand": hash, "what": "image", "on": "nowhere"}]),
    );
    let page = place.run(&["events", "--since", "0", "--session", "s1"]);

    assert_eq!(lacking.code, Code::NoSuchContent);
    assert!(lacking.message.starts_with("input[0]: "), "{lacking:?}");
    assert_eq!(nowhere.code, Code::NoSuchItem);
    let events = result(&page)["events"].as_array().unwrap().clone();
    assert_eq!(events.len(), 3, "{events:?}");
    for event in &events {
        assert_eq!(
            (&event["by"], &event["kind"], &event["board"]),
            (&json!("stand_in"), &json!("handed"), &json!("review"))
        );
    }
    let size = picture.len();
    assert_eq!(
        events[0]["payload"],
        json!({"how": "paste", "what": "image", "item": "notes", "size": size, "hash": hash})
    );
    assert_eq!(
        events[1]["payload"],
        json!({"how": "drop", "what": "file", "name": "photo.png", "size": size, "hash": hash})
    );
    assert_eq!(
        events[2]["payload"],
        json!({"how": "paste", "what": "text", "size": words.len(), "hash": said})
    );

    // The log's events keep what they name from the collector, which deletes what nothing names.
    let until = Instant::now() + Duration::from_secs(20);
    while place.store().join(&nothing).exists() {
        assert!(Instant::now() < until, "the collector is done in time");
        thread::sleep(Duration::from_millis(100));
    }
    assert!(place.store().join(&hash).exists() && place.store().join(&said).exists());

    // The agent reads the picture back into a file, and the text in the answer.
    let out = place.dir.join("handed.png");
    let got = place.run(&["content", "get", &hash, "--out", out.to_str().unwrap()]);
    assert_eq!(
        result(&got),
        &json!({"hash": hash, "size": size, "path": out.to_str().unwrap()})
    );
    assert_eq!(fs::read(&out).unwrap(), picture);
    let read = place.run(&["content", "get", &said]);
    assert_eq!(
        result(&read),
        &json!({"hash": said, "size": words.len(), "text": words})
    );
    assert_eq!(
        code(&place.run(&["content", "get", &nothing])),
        Code::NoSuchContent
    );
    // Nothing of the board changed.
    let board = place.run(&["board", "get", "review", "--session", "s1"]);
    assert_eq!(result(&board)["revision"], 1);
}

#[test]
fn the_collector_trims_old_revisions_and_deletes_what_nothing_names_unless_a_file_it_cannot_read_holds_it_up()
 {
    // A pass a second after the start and every second, with a second of grace (canvas #33).
    let place = Place::new("collect");
    let mut vars = place.vars();
    vars.push(("CANVAS_COLLECT_SECS", "1".into()));
    let collecting = Env::new(vars, None);
    let started = run(&["start".to_owned()], &collecting);
    place.watch(pid(result(&started)));
    let text = |words: &str| ContentHash::of(words.as_bytes()).as_str().to_owned();
    let nothing = place.dir.join("nothing.txt");
    fs::write(&nothing, "named by nothing").unwrap();
    let put = place.run(&[
        "content",
        "put",
        "--kind",
        "text",
        "--file",
        nothing.to_str().unwrap(),
    ]);
    assert_eq!(result(&put)["hash"], text("named by nothing").as_str());
    // 103 revisions: the first, the latest and the newest 100 are kept.
    let document = place.dir.join("plan.json");
    for revision in 1..=103 {
        let shown = json!({"title": "Plan", "items": [
            {"id": "note", "content": {"kind": "text", "text": format!("revision {revision}")}}
        ]});
        fs::write(&document, shown.to_string()).unwrap();
        let applied = place.run(&[
            "board",
            "apply",
            "plan",
            "--file",
            document.to_str().unwrap(),
            "--session",
            "s1",
        ]);
        assert_eq!(result(&applied)["revision"], revision);
    }
    let boards = place.dir.join("data").join("symbios-canvas").join("boards");
    let plan = boards.join("s1").join("plan");
    let stored = |words: &str| place.store().join(text(words)).exists();
    let collected = |done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < until, "the collector is done in time");
            thread::sleep(Duration::from_millis(100));
        }
    };

    collected(&|| !stored("named by nothing") && !stored("revision 2") && !stored("revision 3"));

    assert!(!plan.join("2.json").exists() && !plan.join("3.json").exists());
    for kept in [1, 4, 103] {
        assert!(plan.join(format!("{kept}.json")).exists(), "{kept}");
    }
    assert!(stored("revision 1") && stored("revision 4") && stored("revision 103"));
    let status = place.run(&["status"]);
    let store = &result(&status)["store"];
    assert_eq!(store["cap"], symbios_canvas_protocol::MAX_STORE_BYTES);
    assert!(
        store["bytes"].as_u64().is_some_and(|bytes| bytes > 0),
        "{store}"
    );
    assert!(store["collected"]["at"].as_f64().is_some(), "{store}");
    assert!(store["collected"].get("held_up").is_none(), "{store}");

    // A revision that does not read as JSON holds collecting up, and says so, until it is moved away.
    fs::write(plan.join("999.json"), "{\"items\": [").unwrap();
    fs::write(&nothing, "named by nothing, again").unwrap();
    place.run(&[
        "content",
        "put",
        "--kind",
        "text",
        "--file",
        nothing.to_str().unwrap(),
    ]);
    collected(&|| {
        let status = place.run(&["status"]);
        result(&status)["store"]["collected"]["held_up"]
            .as_array()
            .is_some_and(|held_up| {
                held_up
                    .iter()
                    .any(|why| why.as_str().is_some_and(|why| why.contains("999.json")))
            })
    });
    // Two more passes, past the grace.
    thread::sleep(Duration::from_millis(2500));
    let held = stored("named by nothing, again");
    fs::remove_file(plan.join("999.json")).unwrap();

    collected(&|| !stored("named by nothing, again"));

    assert!(held, "nothing is deleted while a file holds collecting up");
    assert!(stored("revision 103"));
}

/// The server `canvas mcp` (canvas #35), run on `messages` with the session `s1` from its environment, as a harness
/// runs it: each answer it wrote, in the order of the requests' ids.
fn mcp(place: &Place, messages: &[Value]) -> Vec<Value> {
    let input: String = messages
        .iter()
        .map(|message| format!("{message}\n"))
        .collect();
    let written = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut vars = place.vars();
    vars.push(("CANVAS_SESSION", "s1".into()));
    symbios_canvas_cli::mcp::serve_from(input.as_bytes(), written.clone(), &Env::new(vars, None))
        .unwrap();
    let written = written.lock().unwrap().clone();
    let mut answers: Vec<Value> = String::from_utf8(written)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    answers.sort_by_key(|answer| answer["id"].as_u64());
    answers
}

/// The JSON object a call of a tool answered with, and whether the call failed.
fn tool_said(answer: &Value) -> (Value, bool) {
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    (
        serde_json::from_str(text).unwrap(),
        result["isError"].as_bool().unwrap(),
    )
}

#[test]
fn an_mcp_client_makes_a_board_shows_an_item_and_reads_the_event_the_press_on_it_makes() {
    let place = Place::new("mcp");
    let started = pid(result(&place.run(&["start"])));
    place.watch(started);
    let document = place.dir.join("song.json");
    fs::write(
        &document,
        json!({
            "title": "Song",
            "items": [
                {"id": "words", "content": {"kind": "markdown", "markdown": "Shall we go on?"}},
                {"id": "play", "content": {"kind": "button", "label": "Go on", "value": "presses"}}
            ],
            "state": {"presses": 0}
        })
        .to_string(),
    )
    .unwrap();
    let call = |id: u64, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    };

    let made = mcp(
        &place,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-11-25", "capabilities": {}}}),
            call(
                2,
                "canvas",
                json!({"args": ["board", "apply", "song", "--file", document.to_str().unwrap(), "--show"]}),
            ),
        ],
    );
    let shown = mcp(
        &place,
        &[call(3, "canvas", json!({"args": ["board", "get", "song"]}))],
    );
    stand_in(&place, "song", json!([{"click": "play"}]));
    let heard = mcp(
        &place,
        &[call(
            4,
            "canvas_wait",
            json!({"by": "stand_in", "secs": 20}),
        )],
    );

    assert_eq!(made[0]["result"]["serverInfo"]["name"], "symbios-canvas");
    let (applied, failed) = tool_said(&made[1]);
    assert!(!failed, "{applied}");
    assert_eq!(applied["result"]["created"], true);
    let (board, failed) = tool_said(&shown[0]);
    assert!(!failed, "{board}");
    let items: Vec<&str> = board["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(items, ["words", "play"]);
    let (page, failed) = tool_said(&heard[0]);
    assert!(!failed, "{page}");
    let events = page["result"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{page}");
    assert_eq!(events[0]["by"], "stand_in");
    assert_eq!(events[0]["board"], "song");
    assert!(page["result"]["next"].as_u64().is_some());
}

#[test]
fn xy_pad_moves_both_axes_and_clamps_to_the_grid() {
    let place = Place::new("xy-pad");
    place.watch(pid(result(&place.run(&["start"]))));
    let path = place.dir.join("pad.json");
    fs::write(&path,json!({
        "title":"XY", "state":{"x":50,"y":50},
        "items":[{"id":"pad","content":{"kind":"slider","value":"x","y_value":"y","min":0,"max":100,"step":1}}]
    }).to_string()).unwrap();
    let applied = place.run(&[
        "board",
        "apply",
        "pad",
        "--file",
        path.to_str().unwrap(),
        "--session",
        "s1",
    ]);
    assert_eq!(result(&applied)["revision"], 1);
    for (u, v, x, y) in [
        (0.01, 0.01, 0, 100),
        (0.99, 0.99, 100, 0),
        (0.5, 0.5, 50, 50),
    ] {
        let state = stand_in(
            &place,
            "pad",
            json!([{"drag":"pad","from":[0.25,0.25],"to":[u,v]}]),
        );
        assert_eq!(state, json!({"x":x,"y":y}));
    }
    assert!(place.run(&["stop"]).is_ok());
}
