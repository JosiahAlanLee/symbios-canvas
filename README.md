# symbios-canvas

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A persistent desktop canvas and CLI that lets AI agents and people work together visually in real time.
See [Leviathan instrument boards on Linux](docs/leviathan-boards.md) for the Muse, FPGA and FOF workflow.


Instead of squeezing tables, diffs, diagrams, 3D scenes, or interactive controls into a terminal scrollback, an agent drives a shared desktop window over a local socket (`canvas`), putting up whatever helps at the moment and reading back the person's clicks, slider moves, notes, and chat replies.

> **Canvas, not harness.** `symbios-canvas` does not replace your agent loop or lock you into a single model or provider. One long-running canvas serves every agent session on the machine, and any harness that can run a CLI command (or speak newline-delimited JSON over a Unix socket) can use it.

Documentation best suited for Agents can be found here: [`docs/agent/README.md`](docs/agent/README.md)

---

## Core Ideas

- **Two-way collaboration:** Agents compose boards from general building blocks; people answer through buttons, toggles, choices, sliders, number boxes, text fields, 2D/3D surface picks, anchored notes, and chat.
- **A small canvas, a growing kit:** The desktop app (`symbios-canvas`) implements general primitives (items, layouts, state, expressions, clocks, tracks, audio, and 3D views) and stays running. Domain-specific workflows (chord charts, slides, plots, code diffs, guitar practice, interactive quizzes) live in the CLI's **kit**, so new commands ship without restarting your open boards.
- **Low latency where it belongs:**
  - **In the canvas (frame-rate / audio-rate):** Live expressions, control feedback, page turns, animations, keyframe tracks, and sample-accurate audio cues run inside the app with zero agent round-trips.
  - **In helpers (milliseconds):** Background processes holding `canvas watch` respond to user events with `state set` or `board patch` in single-digit milliseconds (e.g., interactive quizzes or file watchers).
  - **In the agent (seconds):** One command per intent (`board apply`, `board patch`, `show`), off-screen PNG `snapshot`s to inspect what was drawn, and event pushing instead of polling.
- **Quiet, local, and persistent:** Redraws only when something changes or a clock is running, never asks for the keyboard focus (the desktop may give it once, when its window opens) or raises its window over your work, never plays sound without consent, runs strictly over an owner-only Unix socket, and persists boards, revisions, state, notes, chat, and content-addressed files to disk across restarts.

---

## What It Supports

Built across Milestones M1–M6 (Linux-first, Wayland & X11):

- **Rich 2D content:** Plain text, Markdown, PNG/JPEG images (with region/point `marks`), CSV/JSON tables, styled text with inline clickable `links`, syntax-colored `code` views & `diff`s, and interactive SVG-like `draw` vector canvases with shape picking and tooltips.
- **Layouts & presentation:** Nested `row`, `column`, `pages`, `scroll`, and `layers` layouts; full-view presentation mode (`F5`) with fixed-size slide scaling and build steps; live `clip_*` wiping (`canvas compare`).
- **Two-way state & logic:** Typed per-board `state`, declarative JSON expression `live` properties, `do` action lists, keyboard bindings, `when` triggers, anchored notes (on boards, items, image pixels, or 3D surfaces), Helpful/Not helpful ratings, `feed` chat with `sent`/`read` receipts, and session listening indicators.
- **Time & animation:** Board `clocks` (with dynamic tempo and loops), keyframed `tracks`, eased `transitions`, `transport` controls, and multi-moment strip snapshots (`canvas snapshot --at ...`).
- **Audio & synths:** WAV/OGG Vorbis playback, synthesized tones/clicks, sample-accurate beat cues scheduled ahead on the audio device via `rodio`, optional desktop chimes, and live-baked `symbios-audio` synth patches.
- **3D & Symbios content:** Orbit-camera `scene` views supporting GLB/glTF models (including separate `.bin`/`.png`/`.jpg` assets up to 256 MiB via chunked uploads), solids, lights, shadows, linked cameras, 3D ray picking, draggable nodes, and glTF animations, as well as live-generated nodes from the Symbios ecosystem (`avatar`, `plant` L-systems, `building` CGA shape grammars, `terrain`, and procedural `texture`s).

*Upcoming (M7):* Store garbage collection & board curation (pinning/archiving), deck/animation export, and an MCP server for agents without a shell.

---

## Architecture

| Crate | Binary | Role |
| :--- | :--- | :--- |
| `symbios-canvas-protocol` | - | Protocol v1 wire types, requests, responses, events, item kinds, and validation (`serde`, no Bevy) |
| `symbios-canvas` | `symbios-canvas` | Desktop app (`bevy` 0.20, `bevy_egui` 0.43, `rodio` 0.22, plus feature-gated Symbios crates) |
| `symbios-canvas-cli` | `canvas` | Fast-building CLI client and domain kit modules (no Bevy dependency) |

### Process, Socket & Storage

- `canvas start` launches `symbios-canvas` in its own process group and waits until it answers on `$XDG_RUNTIME_DIR/symbios-canvas/control.sock` (override with `CANVAS_SOCKET`).
- Requests and replies are newline-delimited JSON; `canvas` prints one JSON object (`{"ok": true, "result": ...}` or `{"ok": false, "error": ...}`) per command.
- Content is BLAKE3-hashed and deduplicated in an owner-only store so files travel once; the store and the boards, with their revisions, state, notes, chat, and clock positions, are persisted under `$XDG_DATA_HOME/symbios-canvas/`, the event logs, the window's size and position, and the app's log under `$XDG_STATE_HOME/symbios-canvas/`, and the person's sound and chime settings in `$XDG_CONFIG_HOME/symbios-canvas/settings.json`.

---

## Quick Start

### Prerequisites

- **Platform:** Linux (Wayland or X11).
- **Toolchain:** Rust managed via [`rust-toolchain.toml`](rust-toolchain.toml) (`rustup`).
- System libraries required by Bevy / audio on Linux: a Vulkan driver (the renderer is built for Vulkan only), and to build, `pkg-config` with the ALSA and Wayland client development files. The X11 libraries are loaded at run time and need no headers, and no PulseAudio or PipeWire headers are needed, as sound goes through ALSA.

### Build

Build both binaries in release mode:

```bash
cargo build --release -p symbios-canvas -p symbios-canvas-cli
```
