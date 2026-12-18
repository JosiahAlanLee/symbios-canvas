//! `canvas mcp` as a harness runs it (canvas #35): its own process, MCP on its stdin and stdout, and no answer of the
//! command line's own after the last message.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
fn canvas_mcp_answers_each_message_on_a_line_of_its_own_and_ends_with_its_input() {
    let mut server = Command::new(env!("CARGO_BIN_EXE_canvas"))
        .arg("mcp")
        .env("CANVAS_SOCKET", "/nonexistent/canvas-mcp-binary-test.sock")
        .env("CANVAS_SESSION", "desk")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "test"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": "canvas", "arguments": {"args": ["help", "say"]}}}),
    ];
    let mut input = server.stdin.take().unwrap();
    for message in &messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);

    let lines: Vec<Value> = BufReader::new(server.stdout.take().unwrap())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    let ended = server.wait().unwrap();

    assert!(ended.success());
    let ids: Vec<u64> = lines
        .iter()
        .map(|line| line["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, [1, 2, 3], "one answer a request, and nothing more");
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 3);
    let said: Value =
        serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(said["result"]["commands"][0]["name"], "say");
}

#[test]
fn canvas_mcp_with_more_words_is_refused_as_any_command_with_words_it_does_not_take() {
    let printed = Command::new(env!("CARGO_BIN_EXE_canvas"))
        .args(["mcp", "now"])
        .env("CANVAS_SOCKET", "/nonexistent/canvas-mcp-binary-test.sock")
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert!(!printed.status.success());
    let answer: Value = serde_json::from_slice(&printed.stdout).unwrap();
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["error"]["code"], "bad_arguments");
}
