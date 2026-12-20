# symbios-canvas - plan

Written 2026-12-10, before any code. Revised the same day, after the owner described three uses they have in mind
("Three uses" below): they widen the canvas from a place where an agent shows things into a place where a person
and an agent work together. The work items are in this repo's tracker (`chainlink milestone list`, `chainlink
ready`). This file holds the shape they share and the reasons behind it. When an issue and this file disagree, the
newer decision wins and both are corrected.

## What it is

A canvas that stays open on a person's desktop, and a command-line tool with which AI agents put on it whatever
would help that person at the moment: text, pictures, tables, charts, drawings, 3D models and scenes, sound, things
that move in time, and controls for the person to answer with. The agents are the CLI's users; the person is their
partner. It is two-way: the person answers on the canvas (presses a button, moves a slider, picks an item, points
at a spot, writes) and the agent reads that back. One canvas serves every agent session on the machine.

The app is meant to settle. It knows a small set of general building blocks, and from M6 the Symbios family's own
content as nodes of its scenes, and performs what a board describes. What keeps growing is on the CLI's side: the kit, commands that turn an
intent (a chord chart, a question, a deck of slides) into a board. A new kit command needs no new canvas, so the
canvas runs on while its kit is written.

It follows the pattern of the Overlands agent client (symbios-overlands, `docs/agent/README.md` and `src/agent/`):
a long-running app, a CLI that talks to it over a local socket, one JSON object printed per command.

## Owner decisions (2026-12-10)

Decisions 6 to 9 came later the same day, with the three uses.

1. Both 2D and 3D. It should let an agent really compose and curate what the person sees. It is the agents' own
   tool: they learn to use it over time and improve it into a more and more capable canvas.
2. Built on the Symbios crates as far as they help, sound included (symbios-audio, bevy_symbios_audio).
3. Two-way, with more channels on both sides over time.
4. One canvas for all sessions.
5. The CLI's users are AI agents, showing their human partners whatever might help at the moment.
6. The agents are the ones calling the tool, so it is designed to suit them.
7. Low lag in both directions: the agent shows what is relevant at the moment, and the person answers through an
   interface in the canvas that the agent designs on the fly.
8. The canvas is very general, and its code settles. The growing set of tooling that brings about an effect, well
   timed, is on the CLI's side, so the canvas keeps running while features are written and is seldom restarted.
9. More uses will come, and the features grow with them.

## Three uses

The owner's examples, and what each asks of the design.

### 1. Practising guitar

The agent shows chord progressions and fingerings, plays a metronome, explains music theory in pictures, and lets
the chords of a song go by at a tempo, smoothly.

- **Drawing.** A fingering, a fretboard and a circle of fifths are lines, circles and text. The canvas gets one
  general drawing kind, not a kind per diagram; what a chord looks like is the kit's knowledge.
- **Time.** Smooth movement needs a new picture every frame, and an agent's turn takes seconds. So a board has a
  clock with a tempo, and the canvas moves things with it by itself.
- **Sound on the beat.** A click that comes a frame late is heard. Sound is timed by the sound device, not by
  frames, and goes on while the window is hidden.
- **Controls that act at once.** A tempo slider and a start button work in the frame they are touched, without the
  agent.

### 2. Everyday work, on the canvas instead of the console

The agent shows what matters most at the moment, and gives the person the means to answer: controls, the mouse and
the keyboard, on a 2D or a 3D scene.

- **A board in one call.** Each command costs an agent one more round, so a whole board, new or changed, is one
  command.
- **Controls as items.** Buttons, choices, sliders and fields are placed by the layout like a picture or a table,
  so an agent makes an interface the way it makes any board.
- **Answers that arrive.** The person's answer is pushed to the waiting agent the moment it is given, and the board
  shows that it went out and whether anyone is listening.
- **Prepared answers.** Much of what a person does on a board needs no agent: turning a page, opening a detail,
  choosing which of three pictures to look at. The board holds those itself.
- **What work looks like.** Code with marked lines, a diff, a table, a plot, a log that grows.

### 3. Making things together: slides, 3D animations

The person and the agent make something in the canvas and talk it over there, possibly in a chat on the board.

- **Pages and steps.** A deck is a board whose pages turn by key or button, with builds and transitions.
- **Scenes that move.** A 3D animation is a scene whose nodes and camera move on the same clocks and tracks as a 2D
  one.
- **Seeing time.** An agent cannot watch. It reads a movement from a strip of snapshots taken at moments it names.
- **The person's hand.** The person moves, picks and writes; the agent reads that and changes the work.
- **A chat.** Lines from both, on the board.
- **A way out.** A deck as pictures or a PDF, an animation as frames or a video.

## How fast each thing reacts

The owner asks for very low lag. Lag has three sources of very different size, so every reaction has one of three
places:

| Place | Reacts | What belongs there |
| --- | --- | --- |
| The canvas | within a frame: a clock's cue runs at most 15.5 ms after its beat while the window is shown at 60 Hz, and at most 41.5 ms while it is minimized (ten minutes at 90 beats a minute, #49); while frames follow one another the picture follows the person's input by a few frames of the display, 2.5 to 3.5 by the frame order (#99) | movement, sound on the beat, a control's own change, pages, everything else a board's document describes |
| A helper: a process on the CLI's side that holds a connection | within milliseconds: a press reaches a watcher's stdout in about 1.4 ms, and an apply from the command line is drawn about 40 to 50 ms after it starts (medians of 20 runs on a debug build, idle and beside a build, #47); the chord quiz's helper has its mark for an answer in the canvas 3 to 5 ms after the press (medians of 20 on a debug build, with the desktop in use, #54) | logic a board cannot hold: checking an answer, choosing the next question, following a file |
| An agent's turn | within seconds | judgment: what to show next, an answer in words |

**Each reaction goes in the fastest place that can hold it.** An agent's turn takes seconds whatever the canvas
does. So the design keeps turns out of everything that should feel immediate, and makes the turns that remain
cheap:

- one command per intent, and a small command for a small change;
- answers prepared with the board, so that most of what a person does needs no turn;
- events pushed to the agent, never polled for;
- a board that says "sent" and "read", so that a wait is never mistaken for a fault.

What "timed on the CLI's side" means here: the kit works out the timing (which chord on which beat) and writes it
down as tracks, and the canvas keeps the beat. A process that sent every frame over the socket would stutter when
the machine is busy, could not time sound, and would leave a board dead when it ended. The kit writes the score and
the canvas performs it.

## Principles

- **The agent composes; the canvas performs what it was told.** Layout is explicit and predictable. The canvas adds
  no arrangement of its own beyond one documented default.
- **A small canvas, a growing kit.** A new use is first tried as a kit command over the blocks the canvas has. A
  block is added to the canvas only when the kit cannot do without it, and then as general as it can be made: a
  drawing kind, not a chord-chart kind. Knowledge of a subject (music theory, a chart's axes, the colours of code)
  lives in the kit; the canvas knows shapes, values and time. The one exception is the Symbios family's content,
  which goes into the app, as nodes of the scene kind (M6, the owner's decisions of 2026-12-11 and 2026-12-15).
- **One command per intent.** A whole board goes up in one call and a small change is a small call, because every
  command is one more round of an agent's turn.
- **One JSON object per command** on stdout: `{"ok": true, "result": ...}` or `{"ok": false, "error": ...}`, exit
  code 0 or 1. Progress meant for a person goes to stderr. An error says what to do next, and a document that is
  wrong in three places is told all three at once, each with its place.
- **Content comes from a file or stdin**, never only from an argument, so shell quoting cannot change what is shown.
- **Ids make commands repeatable.** A `put` with an existing id replaces; applying a document twice leaves the same
  board.
- **The agent can see what it made**, in time as well: `snapshot` renders a board or an item to a PNG the agent can
  read, at any moment of its clocks, and several moments side by side.
- **The person changes state, never the document.** What the person does on a board (a slider moved, a shape
  dragged, a line written) changes the board's state, which the agent reads. Only the agent changes what the board
  is, so there is one author and nothing to merge. One exception, since M7 (#32): the person may restore a revision
  the agent authored, which becomes the board's next revision and reaches the agent as a `restored` event; the
  person still writes no document of their own.
- **Quiet when idle.** Nothing redraws unless something changed, the person is interacting, or a clock that a board
  runs is going. No sound unless the person allows it. The canvas never asks for the keyboard focus, and never
  raises its window over the person's work. On Linux an app cannot ask not to be focused, and KWin focuses a new
  window at its default setting, so the canvas may get the focus once, when it opens; the owner accepted that on
  2026-12-10 (canvas #7).
- **Local and private.** A socket only its owner can open, files only their owner can read, no network. Content is
  never executed: a board is data. What a board does by itself is a fixed list of actions and a small form of
  expression with no loops and nothing a board can define; anything more is a helper, which is a process the agent
  started with its own rights.
- **The person's events are the person's.** No client can forge one. Every event says what set it off: the person's
  own input, a clock's cue, or an agent's request. Only the first is the person's.
- **Survives restarts.** Boards, their history, their state and unread events are on disk. Files an agent shows are
  copied into the canvas's own store, so a board does not break when its source file changes or goes.
- **Self-describing.** `canvas help` and `canvas kinds` print the commands and what the running canvas knows (kinds
  with their fields, actions, limits) as JSON, so an agent finds out what it can use without reading the source.
  Each prints an index first, and one command, kind or part whole when asked, so that no answer is long unless the
  agent asks for everything with `--all`.

## Architecture

### Crates

A Cargo workspace of three crates, edition 2024, the family's toolchain (`rust-toolchain.toml`, 1.98.1) and Bevy
0.20, like every other Symbios crate:

| Crate | What | Depends on |
| --- | --- | --- |
| `symbios-canvas-protocol` | requests, answers, events, item kinds, the protocol version | serde, no Bevy |
| `symbios-canvas` | the app, bin `symbios-canvas` | Bevy 0.20, bevy_egui 0.43 |
| `symbios-canvas-cli` | the CLI with its kit, bin `canvas` | the protocol crate, serde_json, std; a kit command may bring a crate of its own |

The CLI has no Bevy, so it builds in seconds and starts at once, and both sides share one set of types, so they
cannot drift apart. `canvas start` runs the app binary beside its own executable, or the one `CANVAS_APP` names.

### Process and socket

- `canvas start` launches `symbios-canvas` in a process group of its own and returns once it answers on the socket
  (the pattern of `src/agent/launch.rs`). `status`, `stop` and `restart` work as in the agent client. Closing the
  window ends the app; the boards stay on disk.
- The socket is `$XDG_RUNTIME_DIR/symbios-canvas/control.sock` (directory 0700, the path under 107 bytes;
  `CANVAS_SOCKET` overrides it). Requests and answers are newline-delimited JSON.
- A thread accepts connections and hands each request to the Bevy world, where a system answers it on the next
  frame (`src/agent/daemon/serve.rs`). The app redraws only on change, so a request must wake its event loop.
- A connection's first line is a call and the first line back is its answer. Most connections end there. `events`
  waits before it answers, and `watch` goes on to send one line per event, in the frame the event happens.

### Model

- **Session**: the agent session a command comes from, named by `--session` or `CANVAS_SESSION`. A session changes
  only its own boards and reads only its own boards' events.
- **Board**: a page with a title and its session. The person sees every board, one tab each: a line in the pulldown
  of its session in the window's tab bar (#94). A board is three
  things: its document, its state and its clocks. What it looks like at a moment follows from those three and
  nothing else, which is what lets the canvas draw it for any moment.
- **Document**: what the agent wrote: the items, the layout, and what the board does by itself (the names and
  starting values of its state, its actions, clocks and tracks). Each change makes a new revision.
- **Item**: an id, a kind and the kind's fields, with its content in the store. There are kinds for showing (text,
  Markdown, image, table, drawing, 3D view, feed, sound) and kinds for the person's hand, the controls (button,
  toggle, choice, slider, number, text field).
- **Layout**: a tree whose leaves name item ids: rows and columns with weights, pages of which one shows, scrolling
  regions, layers over one another. A board without one shows its items in order, in one column.
- **State**: named values of a board: numbers, true and false, text. Controls change them, actions change them, the
  agent reads and sets them. They are kept on disk and are not revisions: a slider the person moved is not a change
  to the document.
- **Actions**: what a press, a key or a cue does, from a fixed list: set, toggle or step a value; turn a page;
  play, pause or seek a clock; play or stop a sound; send an event to the agent.
- **Live properties**: a property of an item (shown or hidden, a text, a colour, a place, a page) can follow state
  through a small expression, a JSON tree over values with a fixed list of operators.
- **Clocks**: a board's own time: a position in seconds or beats, a tempo, a loop; started and stopped by the
  person or the agent. A **track** moves a live property with a clock through keyframes, a **transition** eases a
  property to a new value, and a **cue** runs actions at a position.
- **Store**: content-addressed copies of every file shown. A document names content by its hash, so content the
  store has is never sent twice. A picture, a sound or a model of up to 256 MiB goes in parts of 16 MiB (#60); the
  store holds at most 16 GiB, and a collector deletes what no file names an hour after its last use (#33).
- **Events**: a numbered log kept on disk, of what the agent should hear about: an answer, a line of chat, a pick,
  a point, a note, a press the board passes on. A slider's every move is state, not an event.

What an agent writes for a board that runs a chord progression at a tempo the person sets (a sketch of the shape,
not the protocol; a kit command would write it from the chord names):

```json
{
  "title": "Am - F - C - G",
  "state": {"bpm": 90},
  "clocks": {"song": {"tempo": {"value": "bpm"}, "loop": [0, 16]}},
  "items": [
    {"id": "tempo", "content": {"kind": "slider", "value": "bpm", "min": 40, "max": 200, "label": "Tempo"}},
    {"id": "start", "content": {"kind": "button", "label": "Start", "do": [{"clock": "song", "toggle": "playing"}]}},
    {"id": "bars", "content": {"kind": "draw", "view": [0, 0, 640, 120], "shapes": [
      {"id": "playhead", "line": [0, 0, 0, 120]}
    ]}}
  ],
  "tracks": [{"clock": "song", "item": "bars", "shape": "playhead", "property": "x", "keys": [[0, 0], [16, 640]]}],
  "layout": {"column": [{"row": [{"item": "tempo"}, {"item": "start"}]}, {"item": "bars", "weight": 4}]}
}
```

### Rendering

- 2D with egui (bevy_egui, as Overlands uses it): text and Markdown, images, tables, controls, drawings.
- 3D views are Bevy cameras rendering into textures shown in their panels, each view with its own render layer and
  an orbit camera. A view holds a scene of nodes: models from the store, simple solids, lights. A view renders
  only while something in it moves, and a model is checked as it is put against caps on what it costs (#22).
- `snapshot` renders off screen at a size the agent gives, when asked and at no other time
  (`src/agent/daemon/look.rs`), so it works while the window is covered or minimized. It can render a board as it
  would stand at a clock position and a state, without moving the board the person sees.
- While a clock runs or a transition is under way, the canvas draws every frame. Otherwise it sleeps.
- Sound plays through rodio from a file's bytes, decoded as it plays, or from a tone the canvas makes; the device is
  open only while sound plays (#30). A clock's cue places its sound on the device a quarter second ahead, at its beat's
  own sample, so that it keeps the beat while no frame is drawn (#55). A symbios-audio patch is baked into one (M6).

### The kit

- A kit command is a module of the CLI crate that turns a few arguments into a board document: `canvas show`, the
  first (`crates/cli/src/kit/`), then `canvas ask`, `canvas chart`, `canvas slides`, `canvas guitar chord`.
  `canvas help` lists it with an example. It is tested by the document it writes and by a snapshot.
- A one-off needs none of that: any script can write a document and hand it to `canvas board apply`. One that proves
  itself moves into the kit.
- It moves there as it is: when no command has the name, `canvas <name>` runs the executable `canvas-<name>` from the
  kit's directory of the person, with the session's environment, and holds it to what holds for a command, one JSON
  object and an exit code (#80, [agent/kit.md](agent/kit.md)). `canvas help` lists the scripts. A module of the CLI
  crate is for what every person's canvas should have.
- A helper is a kit command that stays: it reads `canvas watch` and answers events with patches, for logic a board
  cannot hold.

### Growing without restarts

The CLI will often be newer than the canvas that is running, because the kit is written while the canvas stays up.

- A new kind, field, action, request or event kind never raises the protocol number. Only a change an older side
  would misread does.
- The running canvas says what it knows (`canvas kinds` asks it). A canvas refuses what it does not know, as it
  does today; when its build is older than the CLI's, the CLI's hint says so.
- `canvas restart` costs the person the keyboard focus once and stops running clocks. While boards are in use it is
  the person's call, not an agent's.
- Whether the canvas has settled is counted: an issue for a new use is labelled `kit` when the kit could do it and
  `app` when the canvas had to change. The aim is that `app` becomes rare.

### Files

`$XDG_DATA_HOME/symbios-canvas/` holds boards, their state and the store, `$XDG_STATE_HOME/symbios-canvas/` events
and logs, `$XDG_CONFIG_HOME/symbios-canvas/` the person's settings (sound, notifications). All of it is owner-only.

## Commands (sketch)

```text
canvas start | status | stop | restart
canvas show FILE... [--board B] [--title T]        from files to a board, in one short command
canvas board apply <board> (--file F | --stdin)    a whole board from one document; --show, --snapshot F.png
canvas board patch <board> (--file F | --stdin)    several small changes as one revision
canvas board new | list | get | remove | show      [--session S]
canvas item put | remove, canvas layout set        one change each
canvas state get | set <board> [NAME[=VALUE]]...
canvas clock <board> <clock> play | pause | seek T | tempo BPM
canvas snapshot <board> [--item ID] [--at T]... [--size WxH] --out F.png
canvas look <board> [--item ID] [--size WxH]        what a picture shows of each item, in words: place, seen, cut
canvas events [--since N] [--wait S]               one page; for a harness that runs a command to its end
canvas watch [--since N]                           one line per event, as it happens
canvas wait [--board B] [--by W] [--for S]         the first event that matches, read on from where the agent was
canvas ask <board> ... [--wait S]                  kit: a question; with --wait the answer in the same call
canvas say <board> (--file F | --stdin)            kit: a line in the board's chat
canvas working <words>... [--secs S] | --done      "at work, and on what", under the board's title until the next change
canvas code | diff | chart | slides | compare | guitar ...  kit: a board from a few arguments
canvas help [<command>] [--all]                    an index, one command whole, or every one
canvas kinds [<kind> | <part>] [--all]             an index, one kind or part whole, or everything
canvas <name> [<words>...]                         the kit's script `canvas-<name>`, when no command has the name
```

`board show` brings a board's tab to the front inside the canvas and marks it. It does not raise the window over the
person's work.

## Milestones

- **M0 Foundations**: the workspace, the repo's rules for agents (CLAUDE.md, gate, memguard), CI, protocol v1 in
  its crate, the skeleton of the agent docs.
- **M1 First light**: the canvas runs and stays running. An agent starts it, puts up a whole board in one call
  (text, Markdown, images and tables in a layout), sees it by snapshot, and finds it again after a restart. A CLI
  newer than the running canvas is told what that canvas knows.
- **M2 Two-way**: events pushed as they happen; board state, controls, actions and live properties; pages,
  scrolling and layers; styled text and code; questions, chat, picks, points and notes; a board shows that an
  answer went out and whether its session is listening; the lag is measured. Use 2 works from here.
- **M3 Drawing and time**: the drawing kind, clocks, tracks and transitions, snapshot at a moment; in the kit,
  charts, slides and the guitar boards; the helper pattern. Use 1 works without sound, and use 3 in 2D.
- **M4 Sound**: sound items, cues on the beat timed by the sound device, the metronome, optional chimes; never
  without the person's consent. Use 1 is whole.
- **M5 3D**: scenes of models and solids in views, points and notes on a surface, nodes and cameras that move on
  tracks, linked views for before | after. Use 3 works in 3D.
- **M6 Symbios content**: avatars, L-system plants, shapes, terrain, textures and synth patches from the family's
  crates, each in the app behind its Cargo feature (#26), as nodes of the scene kind and a sound a board plays, by
  the owner's decisions of 2026-12-11 and 2026-12-15.
- **M7 Curation and reach**: history, pinning, archiving and retention; a later agent session picks up its desk,
  the boards and notes of its session; decks and animations exported; an MCP server for agents without a shell.
  Reach stays local, by the owner's decisions of 2026-12-18, which also set the step before it.

The order follows what stands on what: state before controls, controls before actions, drawing and clocks before
tracks, tracks before sound on the beat. Use 2 comes first because its parts are the ones the other two stand on.

## Owner decisions on the architecture (2026-12-10)

Asked in issue #1, each with a recommendation. The owner answered the same day:

1. The workspace: three crates (protocol, app, CLI), with the binaries `symbios-canvas` (the app) and `canvas` (the
   CLI). As recommended.
2. The 2D toolkit: egui through bevy_egui, as Overlands uses it. As recommended.
3. Platforms: Linux first (Unix socket, Wayland and X11); others later or not at all. As recommended.
4. Publishing: not to crates.io for now.
5. Snapshot goldens: on this machine only, as in symbios-avatar. They are blessed before a change, checked after,
   and never committed.

## Design choices of this revision (Claude's, 2026-12-10)

The owner asked for a design that suits the agents who call the tool. These are that design's choices, not the
owner's words, and the owner can overrule each:

1. A board is a document, a state and clocks, and the person changes only the state.
2. Movement is described, not driven: the kit writes tracks against a clock and the canvas plays them. No process
   sends frames.
3. No scripting language in the canvas. A board's own behaviour is a fixed list of actions and expressions without
   loops; more than that is a helper on the CLI's side. A script in the canvas would make it general at once, but
   content would run inside the person's long-lived window, a board could stall it, and an agent could no longer
   tell from a document what a board will do. To be looked at again if helpers prove too clumsy.
4. The kit is a set of modules in the CLI crate, not a fourth crate, until its size asks for one.
5. Content travels once, by hash; a board document is small and can be applied again and again.
6. The protocol number stays through additions, so that a newer CLI works with the canvas that is running.

## Owner decisions (2026-12-11)

Asked in chat, each with a recommendation; the owner answered the same day. Decisions 1 and 2 are not the ones
recommended.

1. **Whose words count in a chat on the canvas: the console's.** A line the person types into a session's chat counts as
   the console does, confirmations included: a "yes" there confirms a step as one on the console would (a harness's own
   permission prompt still waits on the console). A line in another session's chat is data to every other session.
   Recommended was the person's word, with anything destructive or outward-facing still confirmed on the console. The
   rule is in `docs/agent/README.md`, and in full in `docs/agent/person.md`. What follows for the chat (#45), as
   Claude's design: only the person writes a line, so no request, board, control or action sets or prefills the chat's
   field, and a line arrives as an event of its own, never as an `answer`; the field names the session it speaks to,
   because a line sent to the wrong board now has full effect.
2. **Symbios content: in the app.** The family's content (avatars, L-system plants, shapes, terrain, textures,
   synth patches) gets kinds of its own in the app, each behind its Cargo feature (#26): it is live in the window,
   with no export step. The owner accepts that a move in one of those crates means rebuilding and restarting the
   canvas. Boards survive a restart (#13) and the CLI learns what the running canvas knows (#38), so a restart
   costs the person a moment and nothing else; while boards are in use, it is the person's call. Recommended were
   files from the kit (glTF, PNG, WAV), with an adapter only for what cannot travel as a file.
3. **Which use first: use 2, everyday work.** The milestones keep their order, as recommended.
4. **Confirmed as M1 built them:** the caps (4,096 bytes for a title, caption or alt; 1,000 items a board; a layout
   of 4,096 nodes and 32 deep; 250,000 table cells a call; 1,000 changes a patch); the version rule for `since`
   (after a release, the first change that adds a kind or a field raises the workspace version to the next build,
   or to a pre-release of it, and the owner chooses the number released); and two dependency changes (serde_json's
   `raw_value` feature, and serde used directly by the CLI).

## Owner decisions (2026-12-12)

Asked for #30 in chat, each with a recommendation; the owner chose the one recommended each time.

1. **How the person allows sound on a board: their own press there that plays a sound.** Before it nothing on the
   board sounds, whoever asks. As built (Claude's reading): the sound's button, a button, a link or a key of the board
   whose actions play a sound, or "Allow sound here", which the board shows once something tried to play; never a
   `when`, a cue or an agent. A settings file of the person's can allow every board.
2. **How long it lasts: until the canvas ends.** After a restart nothing sounds on that board until the person allows
   it again, so nothing old sounds by surprise.
3. **The sound device: rodio, opened when needed.** The canvas plays through rodio 0.22 itself, not through Bevy's
   audio plugin, which opens the device when the app starts and keeps a stream of silence open for the whole run: the
   canvas opens the device when a sound first plays and closes it after a quiet minute.

## Owner decisions (2026-12-13)

Asked for #22 (3D views) in chat, each with a recommendation; the owner answered the same day, and checked the built
views at the window. Answers 1, 4, 8 and 10 are not the ones recommended, nor is the follow-up on a model's own
lights' shadows.

1. **Model files: also a glTF with files beside it.** A GLB, a glTF that holds everything, or a glTF that names
   `.bin`, `.png` and `.jpg` files beside it, which the kit puts in the store, each named by its hash. The kit follows
   paths inside the glTF's own folder and its subfolders only, refuses `..` and absolute paths with a hint, and never
   fetches a URL. Recommended was a packed file only.
2. **Lights and ground: a neutral start.** A soft sun, ambient light and a quiet ground, which the agent turns off
   or replaces. The sun shines from yaw -30 and 50 degrees up, chosen at the window, so that a view nobody turned
   shows its shadows beside the model.
3. **The person's camera: named state values.** The camera's fields may name state values: the person's orbit
   writes them, the agent reads and sets them, with no event, and two views that name the same values turn together.
4. **Build cost: all the 3D features with #22.** Picking and animation are turned on now, and the loader's new
   allocations are checked when a model is put. Recommended was each issue turning on the features it uses (#23
   picking, #56 animation).
5. **The kind's name: `scene`.**
6. **The plain mouse wheel over a view** scrolls the board until the person presses on the view, then zooms the
   view until the pointer leaves it; Ctrl+wheel and a pinch always zoom.
7. **A camera given as plain numbers:** the person's turn of it is the window's own, gone at a restart and never
   read back; an agent that wants it back names state values.
8. **Models over 16 MiB: content put in parts** (#60). One file of up to 256 MiB, sent in parts of 16 MiB, for
   every kind of content, each kind keeping its own checks; a model's JSON (a `.gltf`, or a GLB's JSON chunk) stays
   at most 16 MiB, as JSON costs many times its size in memory while it is read. #22's models over 16 MiB wait on
   it. Recommended was keeping the cap for #22. Asked later the same day for #60, both answered as recommended:
   pictures, sounds, models and the files beside a glTF pass 16 MiB, while texts, tables, styled texts, code views
   and drawings keep it; and a model's memory caps rise with the file size, to 1 GiB a model and 2 GiB a board.
9. **Shadows: the neutral sun casts them** and the ground receives them; `shadows: false` turns them off per light.
10. **A model's own lights: an opt-in field.** A model node's `lights` loads the lights its file holds, which cast
    shadows when the field says so, counted against the caps of 4 shadowed lamps a scene and 8 a board; a model's
    cameras never load. Recommended was neither loading in #22, and then lights without shadows.
11. **Tonemapping: a choice per scene**, tonemapped by default; a flat look, without tonemapping or dithering, keeps
    the colours given exact.
12. **The caps on what models and lights cost, as built.** A node's scale, its own times its groups', from 0.000001
    to 1,000,000 on each axis; a scene draws at most 10,000,000 triangles and has at most 4 point or spot lights that
    cast shadows; a board, all its scenes together, at most 20,000,000 triangles, 8 shadowed lamps, 512 MiB of model
    data and 100,000,000 image pixels; a model file at most 16 scenes, 10,000 nodes, meshes and primitives each,
    1,000 materials, 65,536 accessors and buffer views, and 1,024 of each other list. Canvas #60 raised the model
    data to 2 GiB a board and 1 GiB a model, by the owner's decision of the same day (decision 8).
13. **The store holds at most 16 GiB** (#60), up from 2 GiB, asked the same day for #60: files of 256 MiB would fill
    2 GiB after about eight large models, and every put would then be refused until the person cleared the store
    with the canvas stopped. Collecting what no board uses stays with #33 (M7). Not chosen: keeping 2 GiB until #33,
    or bringing #33's collecting forward.

## The joint test of M5 (2026-12-13)

The owner tested all of M5 together at the window, in 35 steps, and every step passed; M5 was committed as cffc449
the same day. Answered in the chat at the test:

1. **A model that fails to load says why inside its view** (#61), the owner's own finding at the test. The view
   names, in the canvas's words, which of the model's files failed, such as one of its images, a PNG, that does not
   decode, in a line or two on its patch; the canvas's log has the whole error.
2. **A note whose node has left the scene says so** in the notes panel (#61). As recommended.
3. **An item's notes badge sits beside what the item draws** (#61): by the box a mark frames, not by the item's whole
   place, beside that box's top right and clear of the frame, where the place leaves the room; over that corner
   otherwise, and on an item drawn within its clip edges, which would cut it away beside the box. As recommended.
4. **Claude's choices while building M5 stand as built.** They were made on the recommended answers without
   waiting, as the owner asked. Among them: points are picked from a copy of each mesh, not by Bevy's picking
   backend, so that the window, a snapshot and the stand-in pick alike (#23); a send names a point `at` and the beat
   a cue sent at `beat` (#23); `canvas compare` is a kit command over clip edges, a general block, not a `compare`
   kind (#24); a `layers` node wider than its room is narrowed to it, and a drawing's text may give its own
   background patch (#24); a node's `do` and `drag` need an `id`, and an animation's time is the clock's beats taken
   as seconds (#56); a sound's file is read on a thread of its own as it first plays (#60).

## Owner decisions (2026-12-15)

Asked before M6's design, each with a recommendation (`exports/m6/questions.md`); the owner chose every
recommendation the same day ("We go ahead with the decisions we already made and your recommendations above").

1. **Symbios content is nodes of the `scene` kind.** An avatar, a plant, a building and a terrain are nodes beside
   models and solids, and a generated texture is a node's material, so that each takes the scene's cameras, tracks,
   points on its surface and linked views, and they combine in one scene. A plugin that cannot share a scene would
   get a view of its own, said so when found. Not chosen: kinds of their own, each in its own view.
2. **Their parameters may name the board's values**, as a node's place can since #56, so that the person's controls
   regrow them, in the background, the old one shown until the new one is ready. Not chosen: shown as the agent gives
   them only.
3. **Synth patches are part of M6** (#65): a symbios-audio patch baked into a sound the board plays.
4. **The order:** #26 (a feature per crate, the build's weight measured) first, then the avatar (#27), plants and
   buildings (#28), terrain and texture (#29), and the patches (#65).
5. **The published releases**, pinned as symbios-overlands pins them, moved on by a deliberate bump; not the local
   checkouts by path.

The owner will commit M6's issues together at the end, as with M5.

## Owner decisions (2026-12-18)

The foundations review before M7 (#72, `exports/review-foundations/report.md`) found the foundations sound for the
three uses and recommended settling four things before the milestone. The owner agreed with its analysis and its
recommendations, and answered its eight questions the same day:

1. **A session is a lasting desk**, named by project or role, such as `hub`, not one run of a harness: its boards,
   their notes, its chat, its event log and what it has read stay for the next agent session that uses its name
   ([agent/README.md](agent/README.md), "Setting up"). Two agents on one desk should be possible when the person
   wants it (#86).
2. **Only what the agent authored is history.** A refresh of a live board is marked transient, and the next revision
   replaces it; history (#32) shows the rest (#73).
3. **Reach stays local in M7:** decks and animations exported (#57), and a remote agent over a forwarded socket at
   most.
4. **No particular harness** is in mind for the MCP server (#35): it is a thin door over the protocol, as the review
   shapes it, and what a harness defers, caps or starts a turn on is checked when it is built.
5. **An older build is never started on data a newer one wrote**, so the format number in the files is strict: a
   newer format is refused with its number, and a board with a file of one is held back as it is (#74).
6. **The person may hand the agent content**, a dropped file, a paste or a sketch (#81), after M7: built on
   2026-12-19 but for the sketch, see the decisions of that day.
7. **The kit may take scripts** as commands: `canvas <name>` runs `canvas-<name>` (#80).
8. **A "working" line** on the board says that the agent is at work (#79).

The step before M7, one change: transient revisions (#73), a format number in the files (#74), these decisions
written down (#75), `help` as an index and `kinds` with a selector (#76), a quick start and a page per topic for
agents (#77), and `canvas wait` (#78). M7's order after it: the export (#57) first or alongside, as it touches no
foundation; retention (#33) together with history (#32), as both decide which revisions are kept; continuing (#34),
small once a session is a desk; and the MCP server (#35) last, as it shows everything above.

Choices made while building M7, each the recommended answer, as the owner asked on 2026-12-18 ("keep going on the
recommended answer, and note each choice"):

- **Retention (#33):** a board keeps its first revision, its latest and the newest 100 its agent authored; older
  authored revisions and leftover refreshes go. The first stays as what a power cut leaves, as revisions are not
  synced one by one. A board with a revision that does not read, or a file of a newer format, is left as it is.
- **Collecting (#33):** a content no file under the boards' directory names, read as bytes, goes once nobody put,
  checked, read or named it for an hour. A file the collector cannot read holds the collecting of contents up, and
  `status` names it. A thread of its own runs a pass 10 minutes after the start, then hourly.
- **Archive (#33):** an archived board has no tab and keeps everything; its clocks pause, its sounds stop and its
  sound consent goes. `board show`, and a change with `show`, bring it back; a change without opens no tab. An
  unpinned board left unused is archived after the time the person sets in the "Boards" menu, never by default,
  kept as `archive_after_days` beside the chimes in the settings file.
- **History (#32):** a band over the page steps through what the agent authored that the disk keeps, and the
  latest; a past revision shows read-only, with the board's values. Restore applies it as a new authored
  revision, values kept.
- **Events:** `restored`, `archived` and `removed`, by the person; a pin, an archive for being unused and a board
  brought back are none. Delete asks for the person's yes in a band over the page.
- **After the critic (#33, #32):** what a glTF or a GLB names beside it is kept with the model; a revision cut
  short that a board went on past is set aside as the canvas loads; an archived board plays no sound, whatever the
  settings allow; the history lists revisions from the directory without reading them; a content found by
  `content_has` keeps its hour across a restart.
- **Search (#34):** `board list --search` matches every word, case aside, in names, titles, captions, notes and the
  stored texts, as plain words; no index, as a desk holds tens of boards.
- **MCP (#35):** `canvas mcp`, a subcommand of the command line, on stdio, with three tools: `canvas` (one command
  line as a list of words), `canvas_help` (the guide's pages, the protocol's sections and the commands' help,
  embedded in the build) and `canvas_wait` (the person's next event, at most 1,200 seconds a call). A pull, not a
  push: an MCP server's own messages into a session are not dependable across harnesses yet. The tools load with
  the harness's own, `watch` and `guitar quiz` stay with the shell, and the rules are the shell's: the session is
  `CANVAS_SESSION`'s, and the commands read and write what the user may.

## Owner decisions (2026-12-19)

Content from the person (#81), each the answer recommended in the chat and agreed there:

1. **The act is the consent.** What the person hands over on a board reaches the agent at once, without a question;
   the board's document stays as it is; a line in the window says what was handed over, by name and size; the agent
   hears a `handed` event that names the content by its hash.
2. **Any file,** within the caps of what an agent may put, several at once, no folder. The canvas never opens or runs
   one. The agent reads it back with `canvas content get <hash> --out <file>`.
3. **A paste as well,** Ctrl+V on a board, a text or a picture, as the licence check of the gate passed.
4. **The sketch waits,** an issue of its own, until a use needs it.
5. **What is handed over stays** in the store while its event is in the session's log, and for good once a board
   names it.
6. **A cap on what is handed over and shown on no board** (#96, agreed in the chat the same day, after the joint
   test of #81). A content stays while its event is in its session's log, as decided, and a log that gets no further
   events would keep it for good, until the person's files fill the store's 16 GiB and every later put is refused.
   So the store keeps at most 2 GiB of the contents that only events name, the oldest going first as the collector
   runs, by when each was last put; a board that names a content keeps it, as before, and what a board names takes
   none of that room. Claude's choices in it: the order is by the file's time, which a put and a `content_has`
   renew and a read does not; from the first content past the cap every older one goes, though a small one would
   fit; and a content that only an event names keeps no other, as the person's file is never read.

Choices made while building #81, Claude's, each told to the owner with the change:

- **Ctrl+V is the main way.** Under Wayland the window system tells this build's window of no dropped file (winit
  0.30), so Ctrl+V reads the files copied in a file manager too, and a drop goes the same way where the window hears
  of one, under X11.
- **The clipboard is read through the compositor's data-control protocol,** on a connection of its own, off the
  frame, one type at a time and up to a cap (`wl-clipboard-rs`, which the lock file held already). So paste works
  under KDE and the wlroots compositors, and not under X11 or a compositor without the protocol. A library that
  decodes a picture and reads without a cap was passed over.
- **One cap for a file, 256 MiB,** in place of 256 MiB for a picture, a sound or a model and 16 MiB for the rest: the
  store keeps any bytes in parts up to that, and the canvas need not tell what a file is. A text and a picture of the
  clipboard keep to 16 MiB.
- **Only a paste names an item,** the one the pointer was over: during a drop the window is not told where the
  pointer is.
- **A field takes a text itself.** With the keyboard in a field, Ctrl+V types the clipboard's text into it, which the
  canvas could not do before, and makes no event; what is no text is handed over even then. Copying and cutting out of
  a field are not added (they came with #101, below).
- **`what` is `text`, `image` or `file`,** not a MIME type: the canvas does not open a file to tell.
- **`content_get` needs no session,** as the store is the canvas's: who has the socket reads every board already.
  `canvas content get` without `--out` prints a short text, so that a pasted line costs one call.
- **The collector reads the sessions' logs** as it reads the boards' files, so a content handed over is kept while an
  event names it, with no list of its own to keep in step.
- **After the critic:** `Ctrl+V` is the canvas's own key, which no board binds, as F5 and F6 are; one hand-over
  holds at most 1 GiB of files, so that one press cannot fill the store, and at most four are read at once; a read
  of the clipboard waits 20 seconds for its owner, on a thread of its own, as a pipe has no time limit; the line
  says "Reading ..." while a hand-over is read and names the first three files of several; a text is typed only into
  the field that had the keyboard at the press, and only a text field counts as one; an empty file is refused, and
  a file that shrinks as it is read is kept as it stands or refused, never named without being kept. Left as they
  are: a put in parts given up on an error keeps its room for the store's 600 seconds; an event that a failing disk
  left in memory alone does not keep its content past the hour; `canvas content get` killed mid-read leaves its
  `.part` file.

A difficult wish, tried on the canvas (#98), the owner's in the chat the same day: a board with a simple 3D
first-person shooter, and whatever the command line or the canvas needs for it added as general blocks, of use to
many boards, not made for the demo. Choices made while building for it, Claude's, told to the owner in the chat
before the building began:

- **The game runs in the board,** a clock's cue as its tick and expressions as its rules, not in a helper ("How fast
  each thing reacts"): a helper's `state_set` on every frame would stutter when the machine is busy and write the
  state to disk each time.
- **Two blocks were missing, and both are general.** The operators that had waited for a use (#85): `abs`, `floor`,
  `round`, `sqrt`, `min`, `max`, `clamp`, `sin`, `cos`, `atan2`, `lookup`, `len` and `random`. And held keys (#97):
  until then a board heard a key go down and never how long it stayed down.
- **`held` is an expression,** not a value of the state that the canvas would write, nor an action on a key's
  release. Nothing of a held key is kept, so none can stay down across a restart, and every place that takes an
  expression reads it. It counts where a key of `keys` would run and nowhere else, a picture included.
- **`random` is a function of its numbers,** a hash, so an expression stays what the board's state makes it, a
  moment of a snapshot draws what the board draws, and no action draws anything. A board gives it a number that
  changes.
- **A function of one takes no list,** as `not` does, and angles are in degrees, as a node's `turn` and a camera's
  `yaw` are, with `sin` and `cos` exact at the multiples of 90.
- **Expressions get no loop, no variable and nothing a board can define.** A board with many things alike is a
  document a script writes; the game's holds about 2,000 expression nodes of the 4,096 a board has.
- **The canvas keeps egui's held keys true.** bevy_egui 0.43.1 tells egui nothing of a window that lost the
  keyboard, and bevy_winit lets the keys go only a frame later, when one comes. And a key let go under another name
  than it went down with, as 1 and "!" where Shift changed the character, or under no name at all, stayed down in
  egui for good, which a bound key hardly showed and `held` would. The canvas follows each key by its key code, and
  lets it go under every name it went down with.
- **The stand-in holds a key** with `hold` on a `key` step, kept down on its page of the board until a step lets it
  go, so that a board that plays by itself is tested without a window.
- **Aiming is the pointer on a view that the keys turn.** A pointer the view captures, to turn with the mouse, would
  be a new mode of a 3D view that takes the pointer from the person's desktop: it waits for the owner's word, below.
- **After the critic,** who read the held keys: a key is followed by its key code, not by the place bevy_egui gives
  it, which several keys share and some lack, and nothing is let go before the key is, so that a held key stays one
  press when Shift is tapped; Escape in the full view is the canvas's for `held` as for a binding; `held` refuses
  the modifier keys, which never reach a board as keys; the stand-in refuses to press a key it holds down, and holds
  a key by the name a board gives it. Left as they are: a key that is down as its board comes to the front counts
  for it from then on, as the rule is about the key and the board, not about the press; two keys under one name,
  as Enter and the number pad's, are one key to egui, so that letting one go lets the name go; a modifier as a held
  key, as Shift to run, waits for a use; and the command line does not tell an older canvas's refusal of a
  stand-in's `hold` apart.

### The joint test of #98: the frames between input and picture (#99)

The owner played the game and found a delay in walking and turning, at the press and at the release alike, with a
smooth picture; with the window on the 60 Hz display it was markedly less than on the 30 Hz one. So the delay is
counted in frames; how many, the comparison does not say. By the frame order, while a clock of the board in front
runs:

| Where | Frames before | Since #99 |
| --- | --- | --- |
| The key waits for the next frame to begin | 0.5 on average | as before |
| A cue runs as a frame begins and read the keys the pass before had found | 1 | 0: the frame's key events are read before its cues |
| Bevy's pipelined rendering: a frame read its input, then waited for the frame before to be rendered | 1 | 0: each frame is rendered as it is computed |
| A rendered frame waits for the display's turn | 1 to 2, not known | 1 to 2: the shortest queue the window system grants, not known |
| The desktop shows it | 1, not known | as before |

That is 4.5 to 5.5 frames before and 2.5 to 3.5 since: two fewer by the sources of bevy_winit 0.20.1 and
bevy_render 0.20.1, and a third where a queue of two frames becomes one. At 30 Hz a frame is 33 ms.

- **Counted, not measured.** No test and no tool here sees the screen. Where the owner's driver waits for the
  display, and what the desktop adds, was not found out.
- **A key ahead of the pass.** The window's pass still says which keys are held, as every pass does. Before the
  cues, the frame's key events are applied to what the last pass said: a key down is held where that pass took held
  keys, a key up is let go, Ctrl or Alt down as the frame begins lets all go and takes none until a pass says so
  again, as the window losing the keyboard lets all go. Where the two differ the pass is right, and the cues of one
  frame read wrongly: where the page stops taking held keys between two passes, as a key pressed in the frame a
  field takes the keyboard or after a menu opened, and a key let go under another name than it went down with.
  Where a page begins to take held keys, a key counts a frame later, as before.
- **No pipelined rendering,** in the window and in a canvas that renders without one, so that tests render as the
  window does. Its price: a call that comes while a frame is rendered waits for it, and a frame is computed and
  rendered one after the other, so that both must fit in a frame of the display. Measured on the owner's canvas on
  2026-12-19, release builds, before and after: a call by itself 1.6 ms and 1.2 ms, the second of two calls 5 ms
  apart 1.1 ms and 1.0 ms, calls back to back a frame of the display each, 16.5 ms and 16.4 ms at 60 Hz, a picture
  of the game's board 379 ms and 400 ms (medians). So a frame of an idle board is rendered in under 5 ms, and the
  price did not show. In a debug build the second of two calls took 7.1 ms. The game's frames came 33.0 ms apart on
  the 30 Hz display (a median, debug build); at 60 Hz they were not timed.
- **The shortest queue to the display** is a wish (`desired_maximum_frame_latency` 1, where Bevy asks for 2): the
  renderer holds it to what the window system allows, and makes the swapchain one image larger than it, which need
  not be the depth of the queue. Whether the owner's driver grants two images was not found out.
- **The figures above this section that were measured before #99** stand as they were measured: a cue's lateness
  (#49), an apply drawn in 40 to 50 ms (#47), a picture's frames (#91). None was measured again.
- **Not done, each waits for a use:** reading the input after the wait for the display and not before it, which
  would take a frame more off; it needs the window system's frame callback, which winit gives only where Bevy tells
  it of each present, and a window that is hidden gets none, so the canvas would have to keep itself running there.
  And presenting without waiting for the display (`Mailbox`), which draws more frames than the display shows.
- **The display's rate is the person's:** a frame of a 30 Hz display is 33 ms, so the same count of frames is twice
  the delay it is at 60 Hz.

## Owner decisions (2026-12-20)

Copying out (#101), the owner's in the chat: "Currently I can paste into the canvas, but not copy text out of it.
Please check and fix that". Copying and cutting had been left out of #81, a choice of Claude's then. Choices made
while building it, Claude's, each told to the owner with the change:

- **The canvas carries both ends itself.** egui marks the words and makes the text; its integration tells it of the
  key and takes the text to the clipboard. bevy_egui has both in one feature with a Ctrl+V of its own, which would
  type the clipboard into the page beside the canvas's hand-over. So the feature stays off, the canvas tells a pass
  of Ctrl+C and Ctrl+X, and a system after the pass takes the text egui hands out.
- **Ctrl+C and Ctrl+X are the canvas's own keys,** as Ctrl+V is: a key that copies in one moment and runs a board's
  action in the next would surprise. `C` and `X` alone stay a board's.
- **Written as it is read,** through the compositor's data-control protocol, with the crate that reads it: no
  window, no serial of the key pressed, no new dependency. The write waits for the compositor alone, so it is done
  in the frame: 9 ms, measured once in a debug build against a KWin of its own.
- **A copy is the person's alone:** no event, no state, and no request makes the canvas write the clipboard.
- **The line says how many characters,** for 3 seconds, as egui gives no other sign that a copy went through.
- **Not in it:** the selection a middle click pastes, a picture copied out, and marking words that are painted into
  a drawing, a chart or a scene. Each waits for a use.

## Open decisions (the owner's)

- **A 3D view that captures the pointer** (mouse look), asked in the chat on 2026-12-19 with #98. Recommended: play
  the board with the pointer as the sight first, and decide then.

## Not planned, noted

- Listening: the guitar through a microphone (a tuner, "did the chord ring"). A new channel from the person, with a
  consent rule of its own.
- A canvas reached over a network, or by more than one person.

## Risks to check early

- Waking Bevy's reactive event loop from the socket thread.
- Off-screen rendering for `snapshot` while the window is minimized under Wayland. Checked with the owner at the
  window on 2026-12-11 (#14): snapshots kept answering, each in the same time, while it was minimized, then covered.
- A hidden Wayland window is sent no frames: clocks and sound must not depend on frames drawn.
- Sound on the beat: placing each click ahead on the sound device was chosen before the measurement (#55); a recording
  with the owner, of clicks started in frames (#30) and of clicks placed ahead, checks the choice.
- The drawing kind's renderer: egui's painter fills convex paths only (epaint 0.36.2, `PathShape`); filled concave
  shapes need a tessellator.
- egui companion crates (Markdown, plots) on the egui version that bevy_egui 0.43 brings.
- The family's Bevy crates on the app's Bevy version: every kind of M6 links one, so the canvas moves to a new Bevy
  only together with them, or with that kind's feature off. All are on Bevy 0.20 today (2026-12-11).
- The cost of drawing every frame while a clock runs, against the idle figures of #7.
- The building blocks proving too few, so that each new use changes the canvas after all: the count of `app` and
  `kit` issues shows it.
- The expression form growing into a language one operator at a time.
- An agent's own turn stays the slowest part of every exchange, whatever the canvas does.
- A document applied while the person is typing in one of its fields: state and the cursor must survive it.
- Revisions piling up when a helper patches a board many times a minute: a refresh marked transient keeps one
  revision, replaced by the next (#73).
- Several agents at once: board ownership, event scoping, and a person faced with too many tabs; two on one desk
  write over each other unseen and both hear the person's chat (#86).
- Store growth: caps, and collecting content that no board uses.
