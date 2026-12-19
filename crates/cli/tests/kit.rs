//! A script of the kit as a shell runs it (canvas #80): `canvas <name>` as a process of its own, which starts the
//! kit's `canvas-<name>`, tells it where the command line is, and prints the script's answer and ends with its code.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// A kit in a directory of its own, private to its owner, removed when the test ends.
struct Kit(PathBuf);

impl Kit {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("scc-kit-binary-{name}-{}", std::process::id()));
        // INTENTIONAL: there is none to remove unless an earlier run with this process's number left one.
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        Self(dir)
    }

    /// Writes the script `canvas-<name>`, run by `sh`. A process of its own writes the file: one that this process
    /// held open for writing would be held open by every child another test starts at that moment, and a file open
    /// for writing is not run ("Text file busy").
    fn put(&self, name: &str, body: &str) {
        let path = self.0.join(format!("canvas-{name}"));
        let written = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s\n' "$1" > "$0""#])
            .arg(&path)
            .arg(format!("#!/bin/sh\n{body}"))
            .status()
            .unwrap();
        assert!(written.success(), "{} was not written", path.display());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// Runs `canvas <words>` with this kit and `input` on its stdin, where no canvas runs.
    fn canvas(&self, words: &[&str], input: &[u8]) -> Output {
        let mut canvas = Command::new(env!("CARGO_BIN_EXE_canvas"))
            .args(words)
            .env("CANVAS_KIT", &self.0)
            .env("CANVAS_SOCKET", "/nonexistent/canvas-kit-binary-test.sock")
            .env("CANVAS_SESSION", "desk")
            .env_remove("CANVAS_KIT_DEPTH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        canvas.stdin.take().unwrap().write_all(input).unwrap();
        canvas.wait_with_output().unwrap()
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        // INTENTIONAL: a directory that is left is the system's to clear.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What a command printed on stdout: one line, which is one JSON object.
fn printed(output: &Output) -> Value {
    let text = std::str::from_utf8(&output.stdout).unwrap();
    assert_eq!(text.matches('\n').count(), 1, "one line: {text:?}");
    assert!(text.ends_with('\n'), "{text:?}");
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_script_calls_the_command_line_that_ran_it_and_its_answer_and_exit_code_are_the_commands() {
    let kit = Kit::new("calls");
    kit.put(
        "pass",
        r#"if [ "$1" = "--describe" ]; then echo "passes its words on to the command line"; exit 0; fi
echo "for a person" >&2
exec "$CANVAS_CLI" "$@""#,
    );

    // A command that works: the script's line is the command's own, and so is the exit code.
    let direct = kit.canvas(&["help", "say"], b"");
    let passed = kit.canvas(&["pass", "help", "say"], b"");
    assert!(direct.status.success() && passed.status.success());
    assert_eq!(passed.stdout, direct.stdout);
    assert_eq!(printed(&passed)["result"]["commands"][0]["name"], "say");
    assert_eq!(
        String::from_utf8_lossy(&passed.stderr),
        "for a person\n",
        "what the script writes for a person reaches the command line's stderr"
    );

    // One that fails, as no canvas runs: the failure is the command's, with its code, and the exit code is 1.
    let direct = kit.canvas(&["status"], b"");
    let passed = kit.canvas(&["pass", "status"], b"");
    assert_eq!(direct.status.code(), Some(1));
    assert_eq!(passed.status.code(), Some(1));
    assert_eq!(passed.stdout, direct.stdout);
    assert_eq!(printed(&passed)["ok"], false);

    // `canvas help` names the kit and lists the script with its line. The script has two seconds for it, which a
    // busy machine may not give it once: asked up to three times.
    let mut help = Value::Null;
    for _ in 0..3 {
        help = printed(&kit.canvas(&["help"], b""));
        if help["result"]["kit"]["scripts"][0].get("does").is_some() {
            break;
        }
    }
    assert_eq!(help["result"]["kit"]["dir"], kit.0.to_str().unwrap());
    assert_eq!(
        help["result"]["kit"]["scripts"],
        serde_json::json!([{"name": "pass", "does": "passes its words on to the command line"}])
    );
}

#[test]
fn a_script_that_reaches_help_while_it_is_asked_for_its_line_starts_no_chain_of_scripts_asking_scripts()
 {
    let kit = Kit::new("chain");
    let log = kit.0.join("runs.log");
    // Its file says the option, in a comment, and it never looks for it: whatever its words, it asks for help, and
    // help asks every script for its line. Should the chain ever not be cut, it ends itself four deep, so that this
    // test fails and the machine is left alone.
    let body = format!(
        "# --describe is not handled here\n[ \"$CANVAS_KIT_DEPTH\" -gt 4 ] && exit 9\n\
         echo \"$CANVAS_KIT_DEPTH $*\" >> {}\nexec \"$CANVAS_CLI\" help",
        log.display()
    );
    kit.put("first", &body);
    kit.put("second", &body);
    let runs = || {
        let runs = fs::read_to_string(&log).unwrap();
        let mut lines: Vec<String> = runs.lines().map(str::to_owned).collect();
        lines.sort_unstable();
        lines
    };

    // Each is asked once. Asked, it runs `canvas help`, which lists the two and asks neither.
    let help = printed(&kit.canvas(&["help"], b""));
    assert_eq!(
        help["result"]["kit"]["scripts"].as_array().unwrap().len(),
        2
    );
    assert_eq!(runs(), ["1 --describe", "1 --describe"]);

    // Run as a command, it runs help, which asks both once, and they ask nobody.
    fs::remove_file(&log).unwrap();
    let passed = kit.canvas(&["first", "now"], b"");
    assert!(passed.status.success(), "{passed:?}");
    assert_eq!(
        printed(&passed)["result"]["kit"]["scripts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(runs(), ["1 now", "2 --describe", "2 --describe"]);
}

#[test]
fn a_script_reads_what_the_command_line_was_given_on_stdin_and_a_bad_one_fails_the_command() {
    let kit = Kit::new("reads");
    kit.put(
        "reads",
        r#"read line; printf '{"ok": true, "result": "%s"}\n' "$line""#,
    );
    kit.put("mute", "exit 0");
    kit.put(
        "fails",
        r#"echo '{"ok": false, "error": {"code": "mine", "message": "m", "hint": "h"}}'; exit 7"#,
    );

    let read = kit.canvas(&["reads"], b"typed in\n");
    assert!(read.status.success());
    assert_eq!(read.stdout, b"{\"ok\": true, \"result\": \"typed in\"}\n");

    let mute = kit.canvas(&["mute"], b"");
    assert_eq!(mute.status.code(), Some(1));
    assert_eq!(printed(&mute)["error"]["code"], "bad_script");

    // A script's own failure is printed as written, and the command line ends with 1 whatever the script ended with.
    let failed = kit.canvas(&["fails"], b"");
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(printed(&failed)["error"]["code"], "mine");

    let unknown = kit.canvas(&["nothing"], b"");
    assert_eq!(unknown.status.code(), Some(1));
    assert_eq!(printed(&unknown)["error"]["code"], "unknown_command");
}
