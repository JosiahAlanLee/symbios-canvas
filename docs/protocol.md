# The canvas protocol, version 1

The messages between the symbios-canvas app and its clients: the `canvas` command line, the tests, and later an MCP
server. They are defined in the `symbios-canvas-protocol` crate (`crates/protocol`), which the app and the command
line both build on, so the two cannot disagree about a message's shape. This page shows every request with its
answer. An agent does not write these itself: it runs `canvas`, which writes the requests and prints the answers.

A test in the crate reads this page: every call in a `json` block must be one the canvas reads, every answer must
fit the result of the call above it, and the tables of codes, kinds and limits must say what the crate says. A
`json printed` block shows what the command line prints in place of the canvas's answer.

## One line in, one line out

The app listens on a Unix socket that only its owner can open: `$XDG_RUNTIME_DIR/symbios-canvas/control.sock`, or
the path in `CANVAS_SOCKET`, which must be absolute. A client connects, writes one call as one line of JSON (UTF-8,
ending in a newline), and reads one answer line back. A connection's first line is a call and the first line back is
its answer; whatever follows is the request's own matter. In version 1 nothing follows for most requests, and the
connection ends with the answer; an `events` call holds it open while it waits for that answer, and a
[watch](#watch) goes on after its answer with one line per event, for as long as it lasts.

While it runs, the canvas holds a lock on a file beside its socket, the socket's path with `.lock` added, with its
process id written in it, so that one canvas at most listens there. A canvas that starts while another answers on
the socket ends at once; one that finds the lock held by a canvas that does not answer, such as one that is
stopping, waits for it, up to 10 seconds. A canvas that stops removes its socket in its last frame, lets the answers
still on their way go out, and lets go of the lock last. So from the moment a canvas is stopping, a client finds no
canvas on the socket, and once the lock is free, it can tell that the canvas has ended.

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_new", "board": "plan", "title": "The plan"}}
{"ok": true, "result": {"board": "plan", "revision": 1, "created": true}}
```

## The call

| Field | What |
| --- | --- |
| `protocol` | The version the client speaks: 1. |
| `session` | The agent session the call comes from. Every call names one but `status`, `stop`, `describe`, `board_list` with `all`, `content_put`, `content_part`, `content_has` and `content_get`. |
| `request` | What the client asks: an object whose `command` names the request, with that request's fields. |

A field the call or its request does not have is refused (`bad_request`), so a misspelt field never passes
unnoticed. The one exception is in [Versions](#versions).

## The answer

`{"ok": true, "result": ...}` when the request worked, `{"ok": false, "error": {...}}` when it did not. The command
line prints the canvas's answer as it came, one object per command, and exits with 0 or 1. For a snapshot it prints
a result of its own, which names the file it wrote ([snapshot](#snapshot)), and so it does for the commands that are
its own, such as `canvas start`, which `canvas help` describes. Each request's result is shown under
[Every request](#every-request). An error has three fields, and a fourth for a document with problems:

| Field | What |
| --- | --- |
| `code` | The kind of failure, for an agent to match on: one of the codes below. |
| `message` | What went wrong. |
| `hint` | What to do next. |
| `problems` | For `bad_document` alone: each problem found, in the document's order, with `at`, where it is (`title`, `items[2]` for the third item, `layout`, `state.bpm` for the starting value of `bpm`, `values.bpm` for the value of `bpm` in a `state_set`), `item`, the id of the item it is in where it has one, and its own `code`, `message` and `hint`. A hint of more than 80 bytes that an earlier problem of the list was given word for word is said once: the later problem's `hint` names where the earlier one is, as "the same as at `items[0]`" (since 0.1.0, canvas #87). The error's own `message` names the first problem, with the first 200 characters of its message. |

| Code | When |
| --- | --- |
| `unknown_command` | The command line has no such command. |
| `bad_arguments` | A command's arguments are missing, unknown or malformed, such as a size that is not `WIDTHxHEIGHT`. |
| `bad_request` | The canvas could not read the call: not a JSON object, or not the shape of any request. Also the last line of a [watch](#watch) whose caller closed its sending side of the connection, which a watch needs open both ways while it lasts. |
| `protocol_mismatch` | The canvas and the client speak different versions. |
| `older_canvas` | The running canvas is of an older build than the command line and lacks what the call uses, or may lack it: it could not read the call, or does not answer its request. The command line answers it in place of the canvas's refusal, from the canvas's [describe](#describe), and names what the canvas lacks where that shows it. |
| `not_running` | No canvas answers on the socket. |
| `session_required` | A request that needs a session came without one. |
| `bad_id` | A name breaks the rules for ids. |
| `no_such_board` | The session has no board of that id. |
| `no_such_item` | The board has no item of that id; or, since 0.1.0, a track or a transition of a document names an item the document lacks ([Tracks and transitions](#tracks-and-transitions)). |
| `no_such_note` | The board has no note of that number: a [note_add](#note_add)'s `to` names no note of its board. |
| `no_such_revision` | The board has no revision of that number. |
| `no_such_state` | The board's document declares no such name in its [state](#state). |
| `no_such_clock` | Since 0.1.0: the board's document declares no such clock in its `clocks`, which a [clock](#clock) request, an action, an expression, a transport or a track names ([Clocks](#clocks), [Tracks and transitions](#tracks-and-transitions)). |
| `no_such_content` | The canvas's store has no content of that hash, or only a copy the disk spoiled: put it with [content_put](#content_put), which mends a spoiled copy too. |
| `bad_content` | Content the canvas cannot show: an image that is neither PNG nor JPEG, or that does not decode, a table whose rows and columns disagree, a snapshot size out of range; or a note whose text is blank, or whose `point` is on an item that is no image, or past its pixels, or, since 0.1.0, whose `at` is on an item that is no scene, or names a `node` the scene does not have ([Notes](#notes)). |
| `bad_layout` | A layout the board cannot take: an empty row or column, a weight that is not a positive number, weights in one row or column that add up past what a number can hold, an item named twice or not on the board, rows and columns nested past the cap; or, since 0.1.0, a live `shown` on a node whose `shown` a track moves ([Tracks and transitions](#tracks-and-transitions)). |
| `too_large` | Content, a table, a title, a board's items, a layout, a patch's changes, a board's state or a text value of it, a board's tracks, a track's keys or a board's transitions, a note's text, or a call line past its cap; a note on a board that holds 200 notes already; or a [watch](#watch) past the watches open at once ([Content and limits](#content-and-limits)). |
| `bad_document` | A whole board, a patch or a state's values, as [board_apply](#board_apply), [board_patch](#board_patch) or [state_set](#state_set) gives them, or the file of `canvas board apply`, `canvas board patch` or `canvas state set`, has problems, each listed in the error's `problems`; nothing was changed. |
| `store_full` | The canvas's store has no room for more content. |
| `fell_behind` | A [watch](#watch) fell behind: its reader read more slowly than its session's events came, and the canvas held 1,000 events for it that it could not send yet. It is the watch's last line, after the events held; watch again from the last `seq` read. |
| `io` | A file could not be read or written. |
| `bad_script` | Since 0.1.0 (canvas #80): a script of the kit, which the command line runs as `canvas <name>`, may not run or did not answer as a command does: it is no file that may be run, it or its directory can be written by others, it printed something other than one answer, or its exit code disagrees with its answer. The command line answers it; the canvas never does. |
| `internal` | Something went wrong inside the canvas: a bug. |

## Versions

The protocol has one number, 1, which every call carries.

- The canvas reads a call's `protocol` before anything else. A call in another version is refused with
  `protocol_mismatch` before the rest is read, since its shape may be one this build does not know.
- `status` and `stop` are read from `protocol` and `request.command` alone, whatever the version, and the rest of
  their line is passed over, `session` included. A command line of another build can always see the canvas and stop
  it; that is what lets `canvas restart` start the canvas of its own build after a rebuild.
- The command line compares the `protocol` that `status` reports with its own, and refuses a canvas of another
  version with `protocol_mismatch` and the same hint.
- The same in every version: a connection's first line is a call and the first line back is its answer, and what
  follows is the request's own matter; `protocol` and `request.command` in a call; `status` and `stop`, and the
  `app` and `protocol` of the status result; the answer's `ok`, `result` and `error`, with `code`, `message` and
  `hint`.
- An addition never raises the number: a new kind, field, action, request or event kind. Only a change that a side
  of the other build would misread does. So the command line is often newer than the canvas that runs, as the kit
  grows while the canvas stays up, and a canvas refuses a call that uses what it lacks as a call it cannot read
  (`bad_request`), or a request it does not answer yet (`internal`). A canvas reads a call past the small line cap
  only for a request it knows to carry content or long values, so a canvas from before `content_put`, `content_part`,
  `board_apply`, `board_patch` or `state_set` refuses a long one, unread, as too large (`too_large`).
- [describe](#describe) says what a canvas has. When the canvas refuses a call so, the command line asks it, and
  answers `older_canvas` in place of the refusal, with the canvas's own words, when the canvas lacks something the
  call uses, which it names. A canvas of an older build that could not read the call may lack what its description
  does not show, such as a request's own new field, and a canvas from before `describe` cannot say what it lacks:
  for either, `older_canvas` says that the canvas may lack what the call uses. Its hint names `canvas restart`, which
  starts the canvas that came with the command line; while boards are in use, a restart is the person's call.
- A client reads answers leniently, as a canvas of another build may say more: it passes over keys it does not
  know, in the answer, its error and the status result; it takes a code it does not know as a failure it cannot
  handle by name (the crate reads it as `Code::Unknown`); and a status field besides `app` and `protocol` that the
  canvas leaves out reads as 0, `[]` or `null`, as the field's kind is.

Before the first release, version 1 still changes where milestones M1 and M2 need it. From the first release on, a
change that a client of the other version would misread raises the number.

A call from a newer client, as the canvas answers it:

```text
{"protocol": 2, "session": "s1", "request": {"command": "board_new", "board": "plan", "title": "The plan"}}
{"ok": false, "error": {"code": "protocol_mismatch", "message": "the running canvas speaks protocol 1 and this client protocol 2", "hint": "use the canvas command from the build the running canvas came from, or run `canvas restart` to start the canvas that came with this command"}}
```

## Ids

Sessions, boards and items are named by ids: 1 to 64 ASCII letters, digits, `-` and `_`, starting with a letter or
a digit. Case counts. `plan`, `fig-2`, `before_v1` and a UUID are ids; `a/b`, `.hidden`, `fig.png` and the empty
name are not (`bad_id`).

An agent chooses its own ids, so that running a command twice leaves the same board. Ids also name files on the
canvas's disk, which is why they leave no room for a path.

## Sessions

A session reaches only its own boards, and reads only its own boards' events. Two sessions can each have a board
named `plan`; each sees its own. The person sees every board, one tab each: a line in the pulldown of its session in
the window's tab bar, whose button carries a tab's mark too, so that a closed pulldown shows it (canvas #94). The
command line takes the session from `--session` or `CANVAS_SESSION`.

## Content and limits

Content travels inside the call: a text or Markdown as a JSON string, a table as JSON, an image's file as base64
(the standard alphabet, padded; RFC 4648). The canvas never reads or writes a path a client names. The command line
reads `--file` or stdin and sends the bytes; for a snapshot, the canvas sends the PNG back and the command line
writes it to `--out`. A relative path therefore means the agent's own working directory, and the canvas keeps
nothing of a snapshot. Since 0.1.0 (canvas #81), [content_get](#content_get) reads a content of the store back by its
hash, as `canvas content get` does into a file: how an agent reads what the person handed over
([Content from the person](#content-from-the-person)).

A content travels once. [content_put](#content_put) keeps it in the canvas's store and answers its `hash`, and an item
names it by that hash from then on, on any board, in place of its bytes ([Items](#items)). [content_has](#content_has)
says which hashes the store lacks, so that a client sends only those; `canvas board apply` does so for the files a
board's document names, and then sends the whole board in one [board_apply](#board_apply), and `canvas board patch` for
the files a patch's puts name, before its one [board_patch](#board_patch). A hash is 32 lowercase hexadecimal digits,
the first 128 bits of the BLAKE3 hash of the bytes, so a client computes it from its own files as the canvas does: a
text's or a Markdown source's UTF-8, an image's file, a table as the JSON object of its `columns` and `rows`, a styled
text as the JSON object of its `spans`, a code view as the JSON object of its fields, those that hold their default
left out, and a drawing as the JSON object of its `view`, its `size` when it gives one, and its `shapes`, which is what
the crate's `Content::stored` writes.

One call carries at most 16 MiB of content. Since 0.1.0 (canvas #60), a picture, a sound and a model may be larger in
the store, up to 256 MiB, each checked as its kind is: [content_part](#content_part) puts such a content in parts of at
most 16 MiB, and an item names it by its hash. A picture past 16 MiB cannot travel in its item, so it is named by its
hash too. A text, a Markdown source, a table, a styled text, a code view and a drawing keep to 16 MiB, as their own caps
bind well before it and their JSON costs many times its size as it is read; so does a model's JSON, a `.gltf` or a GLB's
JSON chunk. The command line puts a content of up to 16 MiB with `content_put` and a larger one in parts, so a canvas
from before `content_part` still takes every content it took before.

| Limit | Value | Past it |
| --- | --- | --- |
| One piece of content in one call: a `content_put`'s, a part of a `content_part`, or an item's content carried in the call; and in the store, a text, a table, a styled text, a code view or a drawing as JSON, or a model's JSON, a `.gltf` or a GLB's JSON chunk | 16 MiB | `too_large` |
| A content put in parts ([content_part](#content_part)), as the store holds it: an image's file, a sound's, a model's file (a GLB or a `.gltf`) or a file beside a glTF | 256 MiB | `too_large` |
| Puts in parts under way at once, each reserving its whole size in the store until it ends | 4 | `too_large` for a new put |
| How long a put in parts waits for its next part | 600 seconds | the put is dropped, its bytes and its room with it, at the next put of any kind |
| A table's columns | 1,000 | `too_large` |
| A table's cells, each row counting as one cell more; and the cells of all the tables one `board_apply` or `board_patch` carries in the call | 250,000 | `too_large` |
| A styled text's spans, and a code view's, a line given as a string or as no spans counting as one; and the spans of all the styled texts and code views one `board_apply` or `board_patch` carries in the call | 250,000 | `too_large` |
| A code view's lines ([Styled text and code](#styled-text-and-code)) | 20,000 | `too_large` |
| A drawing's shapes, its groups and the shapes they hold counted ([Drawings](#drawings)); and the shapes of all the drawings one `board_apply` or `board_patch` carries, in one call | 10,000 | `too_large` |
| A drawing's points: a shape's own, and an item's, all its shapes' together; and the points of all the drawings one `board_apply` or `board_patch` carries, in one call | 4,096 a shape, and 100,000 an item | `too_large` |
| A drawing's groups, one inside another | 16 deep | `bad_content` |
| A scene's nodes, its groups and what they hold counted ([3D views](#3d-views)) | 1,000 | `too_large` |
| A scene's groups, one inside another | 16 deep | `bad_content` |
| A scene's distinct models | 64 | `too_large` |
| A scene's lights, its own and those of its models whose lights load, each model's for each node that shows it | 10 suns, and 64 point and spot lights | `too_large`, at the light that passes them |
| A board's scenes, each rendered into an image of its own | 16 | `too_large`, at the scene that passes them |
| A model's triangles, in its meshes and in the scene it shows | 2,000,000 | `too_large` |
| A model's lists, counted before it is read: its scenes; its nodes, its meshes, and their primitives together; its materials; its accessors, and its buffer views; each other list; and its animations' channels, and their samplers, all its animations together | 16; 10,000 each; 1,000; 65,536 each; 1,024; 65,536 each | `too_large` |
| A model's nodes: trees, each node the child of at most one node, and the entities all its scenes spawn together, a node, a mesh's primitive or a light each | 10,000 entities | `bad_content`, and `too_large` for the entities |
| A scene's node's scale, its own times its groups' along each axis | 0.000001 to 1,000,000 in magnitude, a negative one too | `bad_content` |
| A scene's triangles drawn, each model's for each node that shows it; and a board's, all its scenes together | 10,000,000 a scene, and 20,000,000 a board | `too_large`, at the scene that passes them |
| A scene's point and spot lights that cast shadows, its models' among them; and a board's, all its scenes together | 4 a scene, and 8 a board | `too_large`, at the light or the scene that passes them |
| A model's accessors, the bytes they take as the canvas reads them, with the bytes of a GLB's binary chunk, of the files of the store it names, its morph targets', its animations' keyframes' and its nodes' paths of names | 1 GiB | `too_large` |
| A model's morph targets: a primitive's, the vertices of one, and all of the model's, 48 bytes a vertex a target | 256 a primitive, 466,033 vertices, and 128 MiB | `too_large` |
| A board's models, each distinct model once: the bytes their accessors take as the canvas reads them with their binary chunks' and files' bytes, and their images' pixels | 2 GiB, and 100,000,000 pixels | `too_large`, at the scene that passes them |
| An image, as it unpacks | 16,384 pixels a side, 50,000,000 pixels in all | `too_large` |
| A title, a caption, an image's words (`alt`), a mark's words (`label`), a control's words (`label`, `placeholder`, an option's `label`), or a board's title | 4,096 bytes | `too_large` |
| An image's marks: the regions its item's `marks` give ([Items](#items)); and a code view's marks of lines | 100 | `too_large` |
| A board's marks: those of all its images together | 1,000 | `too_large`, at the item that takes them past it |
| A board's items, as every revision keeps them all | 1,000 | `too_large` for a new item |
| A layout's nodes: its rows, columns and items together | 4,096 | `too_large` |
| A layout's depth: its nodes from the outermost to an item, both counted | 32 | `bad_layout` |
| The size of a `pages` node's page in the full view ([Layouts](#layouts)) | 100 to 10,000 points a side | `bad_layout` |
| A patch's changes | 1,000 | `too_large` |
| A list of actions: an item's `do`, a key's, a `when`'s, a cue's ([Actions](#actions)) | 32 | `too_large` |
| The values one action names: a `set`'s, or a `send`'s `values` | 32 | `too_large` |
| A board's keys | 100 | `too_large` |
| A board's `when`s | 100 | `too_large` |
| An expression's nodes: its operators and its literals together ([Live properties](#live-properties)) | 256 | `too_large` |
| An expression's depth: its nodes from the outermost to a literal or a value, both counted | 16 | `too_large` |
| A board's expressions: the nodes of its items' and its layout's live properties and of the expressions its actions' `set`s set values to, together | 4,096 | `too_large`, at the expression that takes them past it |
| The actions one trigger runs, with the `when`s it sets off ([Actions](#actions)) | 256 | the rest of its actions do not run |
| The `send` events one trigger records, and their values' JSON together | 8, and 1 MiB of JSON | the rest of its actions do not run |
| A board's state: the names its document declares | 1,000 | `too_large` |
| A text value of a board's state | 65,536 bytes | `too_large` |
| The text of a board's state: its starting values' texts together, and its values' texts together | 1,048,576 bytes | `too_large` |
| A board's clocks ([Clocks](#clocks)) | 16 | `too_large` |
| A clock's cues | 256 | `too_large` |
| The cues one clock runs in a frame, when a frame comes late | 32 | the rest are passed over, and the canvas's log counts them |
| A clock's tempo, in beats a minute | 1 to 1,000 | `bad_document`; a tempo that follows the board's state and gives one outside it holds its clock |
| A position in beats: a seek, a cue's `at` and `from`, a loop's ends, a transport's `range`, a track's key, a snapshot's moment | 1,000,000 either side of 0 | `bad_document`; `bad_request` for the request `clock` and a snapshot's moment |
| A board's tracks ([Tracks and transitions](#tracks-and-transitions)) | 256 | `too_large` |
| A track's keys; and the keys of all a board's tracks together | 1,000 a track, and 10,000 a board | `too_large`, at the track that takes them past it |
| A board's transitions | 256 | `too_large` |
| A transition's time, its `secs` | 10 seconds | `bad_document`; and for 0 or less |
| Sounds at once in the canvas, its boards together ([Sound](#sound)) | 32 | the sound that started first stops |
| A sound's file: how long it plays once, as its header says ([Sound](#sound)) | 86,400 seconds | `bad_content` |
| A tone: its pitch and its length | 20 to 20,000 Hz, 0.01 to 60 seconds | `bad_content` |
| An `item_put`, `content_put`, `content_part`, `board_apply`, `board_patch` or `state_set` line: an image or a part at the cap in base64, and a mebibyte | 23,418,200 bytes | `too_large` |
| The line of any other call; the layout a `board_apply` carries, and the layouts of a `board_patch` together, as JSON | 1,048,576 bytes | `too_large` |
| An id | 64 bytes | `bad_id` |
| A snapshot's side, and the side of the page a [stand_in](#stand_in) meets | 16 to 4,096 pixels | `bad_content` |
| A snapshot's PNG | 16 MiB | `too_large` |
| A snapshot's moments ([snapshot](#snapshot)); and a strip of them, its frames and their bands together | 16, and 4,096 pixels a side | `too_large` |
| Everything the canvas's store keeps: each content its boards show or a client put, once, and the whole size of each put in parts under way; since 0.1.0 the collector deletes what nothing names ([Keeping boards](#keeping-boards)) | 16 GiB | `store_full` |
| How long `events` waits | 110 seconds | waits 110 seconds |
| How long the canvas takes to answer a call, after the wait of an `events` call | 30 seconds | `internal` |
| The events the canvas keeps of a session: its newest, by count and by the bytes of its log's lines | 10,000, and 8 MiB | the oldest go, counted in a page's `dropped` |
| An `events` page: its events, and their JSON together | 1,000 events, and 1 MiB of JSON | the rest from `next` |
| A watcher's queue: the events the canvas holds for a [watch](#watch) that it could not send yet | 1,000 events | the watch ends with `fell_behind` |
| Watches open at once, of every session, once those whose readers have gone are dropped | 64 | `too_large` for a new watch |
| A board's notes: the person's and the agents' together ([Notes](#notes)) | 200 | `too_large` for a new note |
| A note's text | 4,096 bytes | `too_large` |
| A feed's entries: the agent's and the person's together ([Chat](#chat)) | 1,000 | the oldest entry goes |
| A board's entries over all its feeds, each counted as the JSON it is kept in | 2 MiB | the board's oldest entries go, whichever feed holds them |
| A `say`: its spans, and the bytes of their words together | 1,000 spans, and 16,384 bytes of words | `too_large` |
| A `working` line: its words, and how long it expects to work ([working](#working)) | 160 bytes of words, and 3,600 seconds | `too_large` for the words, `bad_content` for the time |
| A `board_list`'s `search` | 1,024 bytes | `too_large` |
| A line the person sends in a feed's field | 4,096 bytes | the field takes no more |
| The socket's path | 107 bytes | `bad_arguments` for `CANVAS_SOCKET`, `io` for the runtime directory |

The caps hold for calls. An answer has none: a board's answer describes its items rather than carrying them, a
snapshot's PNG keeps to its cap, and a board's notes, at most 200 of at most 4,096 bytes, fit one
[note_list](#note_list) with room to spare, every byte of them escaped. The canvas stops reading a call line, a table, a
styled text's spans, a code view's lines, spans and marks, a drawing's shapes and points, a patch's changes or the names
of a state where it passes its cap, so none costs more than the cap to refuse; the tables of one `board_apply` or
`board_patch` share one cap, its styled texts and code views another, and its drawings a third, so that a call of many
costs no more than a call of one.

## Items

Every item has an `id`, and may have a `title`, shown above it, and a `caption`, shown below. Its `content` is an object
whose `kind` names the kind, with that kind's fields. A put on an id the board already has replaces that item, which
keeps its place on the board and in the layout. A button, a field, a text, a Markdown, an image, a table, a styled
text, a code view and a drawing may have a `do` as well, beside `content`: a list of actions the board runs by itself as the person
presses, sends from or clicks the item ([Actions](#actions)). A styled text may have `links` as well, named lists of
actions that a click on a span naming one runs in place of its `do` ([Styled text and code](#styled-text-and-code)).
Any item may have `live` beside `content`: properties the board works out from its values each time it draws the
item, such as whether it is shown, or a label that follows a number ([Live properties](#live-properties)).

An agent marks an item for the person to see which one it means. `mark`, `true` or `false`, on any item: a marked item
is drawn with a frame in the theme's accent colour round what it draws, its title, its content or control and its
caption, such as a button's own edges, not the rest of its share of a row; `false` or left out draws none. A live `mark`
decides it in its place, as the board's values change ([Live properties](#live-properties)). `marks`, on an image only,
are regions of it in the stored image's own pixels, from its top left, each `{"at": [x, y], "size": [w, h], "label":
"<words>"}`: a rectangle from its top left corner `at`, or, with `size` left out, a ring round the point `at`, drawn
over the image as it is scaled, once the image has loaded, and cut at the image's edges. `at` is two numbers of at least
0 and `size` two above 0; a region past the image's edge shows what of it is on the image, which may be nothing. A
mark's `label`, when it has one, is drawn beside its region, never on it: below a rectangle, or above it when there is
no room below, right of a ring, or left of it, on one line, on a translucent patch through which the picture shows,
inside the image where it fits and cut at its edges where it does not. Words longer than 40 characters, or than the
image's drawn width holds, are cut short with an ellipsis, and none show where fewer than 4 characters would fit; while
the pointer is over the mark, a tooltip shows them whole. An item holds at most 100 marks, a board's images at most
1,000 together, and a mark's words at most 4,096 bytes, as a title's ([limits](#content-and-limits)). `marks` on an item
that is no image, and an `at` or a `size` that does not keep to that, are `bad_content`; a code view's marks of lines go
inside its content ([Styled text and code](#styled-text-and-code)); more marks, or longer words, `too_large`; in a
document each is a problem at its item, such as `items[2]`, after its `do` and its `live`. Marks past the board's cap
are `too_large` at the item that takes them past it, counted in the document's order, such as `items[7].marks`, after
the document's other problems and before the cap of its expressions ([Live properties](#live-properties)); in a patch,
at the change that takes them past it, the marks it leaves as they were counted first, and in an `item_put` alike. A
change that brings no marks is never refused for them, so that a board can always have marks taken away. A
[board_patch](#board_patch)'s `set` gives an item a new `mark` or new `marks`, or takes them away, without sending the
item again. A photo, marked, with a region and its words, and a point ringed:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "review", "item": {"id": "after", "title": "After", "mark": true, "marks": [{"at": [120, 80], "size": [64, 48], "label": "the crack"}, {"at": [410, 96]}], "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}}}
{"ok": true, "result": {"board": "review", "item": "after", "revision": 3, "replaced": false}}
```

A click on an image whose `do` runs tells its agent where it fell, in the stored image's pixels: each `send` its
actions record carries the pixel as `point` ([Events](#events)).

In place of the field that carries its content, a table's `columns` and `rows`, a styled text's `spans`, a code
view's `lines`, `first`, `diff` and `marks`, or a drawing's `view`, `size` and `shapes`, a content can give `hash`: the hash of a content the canvas's store holds,
as [content_put](#content_put) answers it. The canvas reads it back from its store and checks it as the kind, as it
checks a content that comes in the call: a text must be UTF-8, an image must decode, a table, a styled text, a code
view and a drawing must read and keep to their rules and caps. A hash the store lacks is `no_such_content`. Both at once are refused
(`bad_request`).

| Kind | Fields |
| --- | --- |
| `text` | `text`: shown as written. `hash`, optional: in place of `text`, a text the store holds. |
| `markdown` | `markdown`: rendered. `hash`, optional: in place of `markdown`, a source the store holds. |
| `image` | `image`: a PNG or JPEG file in base64. `hash`, optional: in place of `image`, a file the store holds. `alt`, optional: words that stand in for the image. |
| `table` | `columns`: the columns' names. `rows`: one cell per column in each row; a cell is `null`, `true` or `false`, a number, or a string. A whole number within 64 bits stays exact; any other number is read as the nearest 64-bit float. `hash`, optional: in place of `columns` and `rows`, a table the store holds. |
| `styled` | `spans`: runs of words drawn as one wrapped flow, each a span, an object of `text`, its words, with optional `color`, `background`, `strong`, `italic`, `mono`, `size` and `link`, the name of one of the item's `links` ([Styled text and code](#styled-text-and-code)). `hash`, optional: in place of `spans`, a styled text the store holds. |
| `code` | `lines`: 1 to 20,000 lines, each a string, an array of spans, or an object of `text` or `spans` with, in a diff, `change`, `old` and `new` ([Styled text and code](#styled-text-and-code)). `first`, optional: the first line's number, 1 when not given. `diff`, optional: `true` for a diff, whose lines have the old file's number and the new one's. `marks`, optional: at most 100 marked lines, each `{"line": n}` or `{"lines": [from, to]}`, with an optional `label`. `hash`, optional: in place of `lines`, `first`, `diff` and `marks`, a code view the store holds. |
| `draw` | `view`: the drawing's own units, as an SVG viewBox: `[x, y, w, h]`, its top left corner, then its width and height, both at least 0.000001; y grows downward ([Drawings](#drawings)). `size`, optional: the size it is drawn at, `[w, h]` in points, the view's width and height taken as points when not given, held to 2,048 points on its longer side and narrowed to the board, keeping its shape; a view of another shape is fitted into it and centred. `shapes`: the shapes, drawn in their order, each over the ones before it, each an object of exactly one geometry key and the fields every shape takes. `hash`, optional: in place of `view`, `size` and `shapes`, a drawing the store holds. |
| `sound` | Since 0.1.0. `tone`: a tone the canvas makes, such as `{"shape": "sine", "hz": 440, "secs": 0.5}`, its shape `sine`, `square`, `triangle` or `click`, its pitch from 20 to 20,000 Hz and its length from 0.01 to 60 seconds, which a click may leave out, for 2,000 Hz and 0.03 seconds. `hash`, optional: in place of `tone`, a WAV or an OGG Vorbis file the store holds. `synth`, optional: since 0.1.0 (canvas #65), in place of `tone`, a symbios-audio patch played as a note, `{"patch": {...}, "note": 64, "secs": 0.5, "release": 0.3, "velocity": 0.8}`, each number of it a number or the name of a number of the board's state ([Sound](#sound)); a sound gives one of the three. `label`, optional: words beside its button. `loop`, optional: `true` to play it again from its start each time it ends, until it is stopped; `false` when not given. `volume`, optional: its gain, from 0, silent, to 1, the sound as it is; 1 when not given. It shows a button that plays it and stops it, its label and its length ([Sound](#sound)), and takes no `do` and no `marks`. |
| `scene` | Since 0.1.0 (canvas #22, in the making). `nodes`: 1 to 1,000 nodes, groups and what they hold counted, each exactly one of a `model`, the hash of a GLB, or of a glTF whose buffers and images are inside it as `data:` URIs or are files the store holds, named by their store names, that the store holds (its images PNG or JPEG, and no extension required but those the canvas reads, which `describe` lists); a solid, `box`, `sphere`, `cylinder`, `cone` or `plane`; a `light`, `sun`, `point` or `spot`; or a `group` of nodes; each with its `id`, `move`, `turn` and `scale`, and the fields its geometry takes ([3D views](#3d-views)). `camera`, optional: the orbit camera, its `yaw` and `pitch` in degrees, its `distance` from its `target` [x, y, z], and its vertical `fov` in degrees, each optional; what it leaves out frames the scene's bounds. Each of `yaw`, `pitch`, `distance` and each element of `target` is a number or the name of a number of the board's state, which the camera follows both ways ([3D views](#3d-views)). `size`, optional: the size it is drawn at, `[w, h]` in points, 640 by 400 when not given. `background`, optional: the colour behind it, a name or `#rrggbb`. `ground`, optional: `false` for none, or the ground's `color`, `y` and `radius`. `ambient`, optional: the ambient light, a factor of the neutral one, 0 for none. `tonemapping`, optional: `false` draws each colour exactly as given. `orbit`, optional: `false` keeps the person's hand off the camera. Its item's `do` runs as the person clicks it, and its `send` carries the point of the scene the click hit ([3D views](#3d-views)); it takes no `marks`. |
| `feed` | `chat`, optional: `true` for a field under the entries, in which the person writes a line and sends it to the board's session ([Chat](#chat)); `false` when not given. A feed holds no content of its own: its entries come from [say](#say) and from its field, and it takes no `do` and no `marks`. |
| `button` | `label`: the words on the button. `value`, optional: the name of a number in the board's state, to which each press adds 1. Each press is a `press` event as well ([Events](#events)), unless the item has a `do`, which runs in its place; a button has `value`, a `do` or both. |
| `toggle` | `label`, optional: words beside the checkbox. `value`: the name of a `true` or `false` value in the board's state; the checkbox is ticked while it is `true`, and a click flips it. |
| `choice` | `label`, optional: words above the options. `value`: the name of a number or a string in the board's state, of the options' type. `options`: 1 to 100, each the number or the string it sets, or an object of that `value` and a `label` shown in its place; all numbers or all strings, no two the same. The option equal to the value is selected, none when no option is, and a click on an option sets the value to it. `style`, optional: `buttons`, side by side, the default; or `list`, one per line as radio buttons. |
| `slider` | `label`, optional: words above the slider. `value`: the name of a number in the board's state. `min`: its left end. `max`: its right end, above `min`. `step`, optional: what a move keeps to, counted from `min`; any value within the range when not given. A value out of the range shows at the nearer end and stays as it is until the person moves the slider, which sets a value within the range. |
| `number` | `label`, optional: words beside the box. `value`: the name of a number in the board's state, which the person drags left or right to change, or clicks to type into; a number typed counts once Enter is pressed or the box is left. `min`, optional: the least value it sets. `max`, optional: the most. `step`, optional: what the values keep to, counted from `min`, or from 0 without one, and how much a drag of one point changes the value; 1 a point, and any value, when not given. |
| `field` | `label`, optional: words above the box. `value`: the name of a string in the board's state, which follows the text as the person types. `lines`, optional: 1 to 40, how many lines the box shows, 1 when not given; a box of one line takes no line end. `placeholder`, optional: words shown, greyed, while the text is empty. |
| `transport` | Since 0.1.0. `label`, optional: words above it. `clock`: the name of a clock the board's `clocks` declares ([Clocks](#clocks)). `range`, optional: `[from, to]` in beats, `from` below `to`, each within 1,000,000 either side of 0, the ends of its slider; the clock's loop when not given, and no slider when the clock has none. It shows a button that plays the clock while it stands and pauses it while it runs, the clock's position in beats to one decimal, and the slider, which seeks it. |

The last seven kinds are controls, which the person operates. Each but a transport, which names a clock in its
place ([Clocks](#clocks)), names with `value` a value of the board's [state](#state), as a button with a `do` need not, shows it as it stands, and changes it in the frame the person touches it, without the agent, which
reads what the person set with [state_get](#state_get). Its `value` must be a name the board's `state` declares, of
the type the control shows: a number for a button, a slider and a number, `true` or `false` for a toggle, a string
for a field, and for a choice the type of its options. A `board_apply` checks the document as a whole, its items
against its `state`. In a `board_patch` each change meets the board as the changes before it left it: a patch may
declare a name and put a control on it, and a `state` change that declares a name no more, or gives it a starting
value of another type, while a control shows it, is a problem at that change. An `item_put` meets the board's state
as it is. A name the state does not declare is `no_such_state`, and one of another type `bad_document`; in a
document each is a problem at its control's value, such as `items[3].content.value`. A control holds no content: it
has no `hash`, it travels in the call, and the canvas keeps it as it was put. So does a feed, which is no control: its
entries are kept beside the board, not in its document ([Chat](#chat)).

`canvas kinds` prints the running canvas's kinds as its answer to [describe](#describe) gives them, or the command
line's own when no canvas answers: a line each with what it shows, and the names of the other parts of the answer;
`canvas kinds <kind>` gives one kind whole, its fields with their types, its limits and its own live properties,
`canvas kinds <part>` one part, such as `canvas kinds actions`, and `canvas kinds --all` all of it, with the live
properties every kind has said once, under `live`.
Each kind and field also names `since`, the first build of the canvas that has it: a new kind or field never raises
the protocol number ([Versions](#versions)).

`board_get` answers items as the board holds them. It describes each item's content rather than carrying it, so that a
board's answer stays short: `hash` names the canvas's copy, 32 hexadecimal digits that are the same for the same bytes,
which an item can name in place of its content, and `size` is its length in bytes, a table's, a styled text's, a code
view's and a drawing's as the JSON object the store keeps. An item's `do` and `links` come back as they were put, and the board's `keys`
and `when` beside its items. The canvas keeps its own copy of everything its boards show, each content once, so that a
board survives its source changing or going away. Such an answer is no document to apply:
`canvas board get <board> --document` writes the board as one ([board_get](#board_get)).

| Kind | Fields in `board_get` |
| --- | --- |
| `text` | `hash`, `size`. |
| `markdown` | `hash`, `size`. |
| `image` | `hash`, `format` (`png` or `jpeg`), `size`, `width` and `height` in pixels, and `alt` when it has one. |
| `table` | `hash`, `size`, `columns`, and `rows`: how many rows it has. |
| `styled` | `hash`, `size`, `spans`: how many spans it has, and `links`, when its spans name any: the names of the links they name, sorted, each once. |
| `code` | `hash`, `size`, `lines`: how many lines it has, and `diff`: whether it is a diff. |
| `draw` | `hash`, `size`, `shapes`: how many shapes it holds, its groups and the shapes they hold counted, `view` as it was put, and `drawn`, the `size` it was put with, when it gives one. |
| `sound` | For a file: `hash`, `size`, `format` (`wav` or `ogg`), `rate`, its samples a second, and `channels`; for a tone, `tone` as it was put; for a synth, `synth` as it was put. For each, `secs`, how long it plays once, a synth's at its fields' defaults, and `label`, `loop` and `volume` when it has them. |
| `scene` | The fields it was put with, and `models`: each model's facts by its hash, `format` (`glb` or `gltf`), `size`, `scene`, the glTF scene it shows, `triangles`, `entities`, the nodes and primitives that scene spawns, `images`, `pixels`, those its images hold together, `decoded`, the bytes its accessors take as the canvas reads them, `animations`, `animation_names`, the name of each, in the file's order, left out for a model of none, `bounds`, and `suns`, `point_lights` and `spot_lights`, its own lights that scene shows; and `bounds`, what its models and solids show together, `[[x, y, z], [x, y, z]]`, left out for a scene of lights alone. |
| `feed` | `chat` when it is `true`, as it was put, and `entries`: how many entries the feed holds now. |
| `button` | The fields it was put with: `label`, and `value` when it has one. |
| `toggle` | The fields it was put with: `value`, and `label` when it has one. |
| `choice` | The fields it was put with: `value` and `options`, and `label` and `style` when it has them. |
| `slider` | The fields it was put with: `value`, `min` and `max`, and `label` and `step` when it has them. |
| `number` | The fields it was put with: `value`, and `label`, `min`, `max` and `step` when it has them. |
| `field` | The fields it was put with: `value`, and `label`, `lines` and `placeholder` when it has them. |
| `transport` | The fields it was put with: `clock`, and `label` and `range` when it has them. |

### Styled text and code

A `styled` item shows spans, runs of words each in a style of its own, as one flow that wraps at the board's width. A
span is `{"text": "<words>", "color": C, "background": C, "strong": true, "italic": true, "mono": true, "size": F}`, of
which only `text` is needed, and it may be empty. A colour `C` is a name the canvas shades for its theme, one of `red`,
`orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink` and `gray`, so that the words stay readable on the dark
theme and the light one alike; or `#rrggbb` in hexadecimal digits of either case, drawn as given whatever the theme. A
name as a `background` is a faint tint of its hue. `strong` draws the words in the theme's strong text colour, as
Markdown's strong text is, unless the span gives a `color`; `italic` slants them, `mono` sets them in the monospaced
font, and `size` is 0.5 to 4 times the body size, 1 when not given. A line end in a span breaks the line. The canvas
shows a styled text's first 100,000 characters, and says how much more it keeps. Any other colour, or a size out of its
range, is `bad_content` at its place, such as `spans[3].color`; a field a span does not have does not read.

A span's `link` names one of its item's links, and makes the span a link: drawn underlined, in the theme's link colour,
or in the span's own `color` when it gives one, and the pointer over it shows the pointing hand. The links are the
item's, beside its `do`: `"links": {"<name>": [<action>, ...], ...}`, on a styled text only, at most 100, each name an
id, given once, and each list checked and capped as a `do` is ([Actions](#actions)), counted toward the board's caps
with the `do`s, its problems at their places, such as `items[2].links.open[0].set.seen`. A click on a span that names a
link runs that link's actions, and never the item's `do`; a click elsewhere on the item runs its `do`, as before, when
it has one. A link runs only where controls are live: on the page in the window, never in a snapshot, and not while the
person picks a spot for a note. A `send` among its actions records the item, the span's words as `label`, cut to 4,096
bytes, and the link's name as `link` ([Events](#events)). `links` on any other kind is `bad_content`, and so is a span
that names a link its item lacks, at the span, such as `content.spans[4].link`: whether the spans come in the call or
by `hash`, which the canvas reads back to check, and in a patch's put that gives the item again without a link its
spans name. A [board_patch](#board_patch)'s `set` gives an item no new `links`, as it gives it no new `do`: put the
item again. A paragraph with a link that sends:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "review", "item": {"id": "intro", "links": {"plan": [{"set": {"seen": true}}, {"send": "opened", "values": ["seen"]}]}, "content": {"kind": "styled", "spans": [{"text": "Read "}, {"text": "the plan", "link": "plan"}, {"text": " first."}]}}}}
{"ok": true, "result": {"board": "review", "item": "intro", "revision": 5, "replaced": false}}
```

A `code` item shows lines in the monospaced font, one row each, beside their numbers, on the theme's darkest or lightest
background, the one a text box has, near black on the dark theme and white on the light one, inside a thin border. A
line is a string; an array of spans; or an object of `text` or `spans`, exactly one of the two, with, in a diff,
`change` and the numbers `old` and `new`. A code view's span takes `color`, `background`, `strong` and `italic`, and
`size`, `mono` and `link` are `bad_content` in it, as every line keeps one height and one font; a line end in a line is
`bad_content` too, at its place, such as `lines[12][3].color` or `lines[4]`. Lines do not wrap: a view wider than the
board scrolls sideways, as a table does, and each line shows its first 2,000 characters. The canvas knows no languages
and no diffs, and draws what it is given: the colours and the changes are the agent's, or a kit command's.

The numbers start at `first`, 1 when not given, and count on, one a line. In a diff, `"diff": true`, each line has two
numbers, the old file's and the new one's, both starting at `first`, shown in two columns before a sign: an added line,
`"change": "added"`, tinted green and signed `+`, counts only the new number; a removed line, `"change": "removed"`,
tinted red and signed `-`, only the old one; and every other line both. A number a line does not have shows blank. A
line that gives `old` or `new` sets that number, and the lines after it count on from it; a line whose numbers do not
follow on from the line before has a thin rule above it, where a new hunk starts. `first`, `old` and `new` are whole
numbers from 0 to 1,000,000,000; `change`, `old` and `new` outside a diff are `bad_content`.

A code view's marks are in its content, beside its lines: `marks`, at most 100, each `{"line": n}` or `{"lines": [from,
to]}`, with an optional `label` of at most 4,096 bytes. A mark's numbers are the view's, the new file's in a diff, and
it covers every line from the first numbered `from` to the last numbered `to`, a diff's removed lines between them too:
each tinted in the theme's accent colour, with a bar of it at the gutter's edge. Its `label` is drawn after the text of
the first line it marks, on one line in the quieter colour, cut at 40 characters, and the pointer over that line shows
it whole. A mark of lines the view lacks shows nothing there; one whose `from` comes after its `to` is `bad_content`.
`marks` beside an item's `content` stay an image's, and on a code item are `bad_content`. Both kinds take a `do`, which
runs as the person clicks the item, and live properties as any item does, but none of their content's own. A diff with a
marked line:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "review", "item": {"id": "fix", "title": "src/run.rs", "content": {"kind": "code", "diff": true, "first": 40, "lines": [[{"text": "fn ", "color": "purple"}, {"text": "run() {"}], {"text": "    start();", "change": "removed"}, {"text": "    start_all();", "change": "added"}, "}", {"text": "fn stop() {", "old": 80, "new": 80}], "marks": [{"line": 41, "label": "starts every board now"}]}}}}
{"ok": true, "result": {"board": "review", "item": "fix", "revision": 4, "replaced": false}}
```

### Drawings

A `draw` item shows a scene of shapes in units of its own, as an SVG picture does. Its `view`, `[x, y, w, h]`, names
those units: the top left corner of what is shown, then its width and its height, both at least 0.000001, with y
growing downward, as on screen. Its `size`, `[w, h]` in points, is the size it is drawn at, the view's width and height
taken as points when it gives none; as an image is, it is held to 2,048 points on its longer side and narrowed to the
board's width, both keeping its shape, and never scaled up past it. So a drawing of small units drawn large gives a
`size`. A view of another shape than its `size` is fitted into it as SVG fits a view box by default (`xMidYMid
meet`): scaled by the smaller of the two ratios, so that all of it shows, and centred in its place. Its `shapes` are
drawn in their order, each over the ones before it, its fill under its stroke. What they draw past the drawing's
place is cut at its edge, as an SVG picture is cut at its viewport: where the view has the shape of the `size`, as
it has when no `size` is given, that edge is the view's own, and in the margins a fitted view leaves, what lies past
the view still shows.

A shape is an object with exactly one geometry key, which says what it is, and the fields every shape takes:

- `line`: `[x1, y1, x2, y2]`.
- `polyline`: `[[x, y], ...]`, 2 points or more.
- `polygon`: `[[x, y], ...]`, 3 points or more, closed by the line from the last to the first. Its edges do not cross:
  a polygon whose edges cross or overlap, or whose points all lie on one line, is `bad_content`.
- `rect`: `[x, y, w, h]`, the top left corner, then a width and a height of at least 0; `radius`, optional, rounds its
  corners.
- `circle`: `[cx, cy, r]`, a radius of at least 0.
- `arc`: `[cx, cy, r, from, to]`, the angles in degrees, clockwise from the x axis as y grows downward, at most 360
  apart. It turns from `from` to `to`: clockwise when `to` is greater, counterclockwise when it is less. A `fill` fills
  the slice from the curve to the centre, or, with `inner`, a radius from 0 to below `r`, the band between `inner` and
  `r`. Its stroke draws the curve alone, with neither `fill` nor `inner`; the slice's outline with a `fill`; and the
  band's outline with `inner`, filled or not. Twelve bands make a circle of fifths.
- `curve`: `[[x, y], ...]`, 3 points for a quadratic Bézier curve or 4 for a cubic one, from the first to the last. A
  `fill` fills it closed by the line between its ends.
- `text`: the words, one line, with `at`, `[x, y]`, the point it is placed at. `size`, optional, is its height in the
  drawing's units, above 0, 16 when not given. `align`, `left`, `center` or `right`, and `valign`, `top`, `middle` or
  `bottom`, say which of its edges or its middle sits on `at`; `center` and `middle` when not given, so that a label
  sits on its point. Its colour is its `fill`. `background`, optional, a colour, draws a patch behind the words as the
  canvas measures them, in the font it draws them in, a quarter of their height larger on each side, its corners
  rounded, at the shape's `opacity` as the words are: a label that reads over any picture, with no guess at how wide
  its words are. A click on the text falls on its patch too.
- `group`: `[<shape>, ...]`, with `move`, `[dx, dy]`, `turn`, in degrees clockwise, and `scale`, a number or `[sx,
  sy]`, each optional, applied as SVG applies `translate`, `rotate` and `scale`, in that order, round the group's own
  origin: a shape's point is scaled first, then turned, then moved. Groups go at most 16 deep.

Every shape may give `id`, an id unique in its item, its groups included; `stroke`, a colour, and `stroke_width`, at
least 0, in the drawing's units, 1 when not given; `fill`, a colour; `opacity`, 0 to 1, 1 when not given; `tip`, words
of at most 4,096 bytes shown while the pointer is over it; and on a line, a polyline, an arc or a curve, `arrow`,
`start`, `end` or `both`, a head at that end in the stroke's colour, sized from its width. With a head at both ends,
each takes at most half of the line, and a head longer than its room is drawn shorter, and narrower with it. A colour
is one of a span's, a name the canvas shades for its theme or `#rrggbb` drawn as given ([Styled text and
code](#styled-text-and-code)). A shape with neither a stroke nor a fill is stroked in the theme's text colour, and a
text without a fill is drawn in it. A line and a polyline have no area: a `fill`, their own or their group's, does not
fill them, does not change how they are drawn, and does not keep them from the theme's text colour when they give no
stroke. A group's `stroke`, `stroke_width`, `fill` and `tip` are those of its shapes that give none, as in SVG, and its
`opacity` multiplies theirs. A stroke's width scales with the drawing and with its groups' `scale`; a group scaled by
two numbers scales it by the square root of their product, the scale of its area, and a text's size alike. The window
blends a translucent colour in linear light, as it blends every colour, so a half-transparent one looks lighter than in
a browser; a snapshot blends it the same way.

A shape with no geometry key, with two, or with a field no shape takes does not read: the call that carries it is
`bad_request`, as any call that does not read, with no place; `canvas board apply` and `canvas board patch`, which
read each item on its own, report it as `bad_document`, at its item or its change; and a drawing read from a file or
from the canvas's store that holds one is `bad_content`. A field a shape's geometry does not take, such as `radius` on a
circle, `inner` on anything but an arc, `at` on anything but a text, or `turn` on anything but a group, reads, and is
`bad_content`. A drawing's numbers are finite and at most 1,000,000 in magnitude. Each fault is refused at its place,
such as `items[2].content.shapes[4].group[1].fill`: a colour that is none, an id given twice, a polygon whose edges
cross, a text with a line end, `bad_content`; an id that is not one, `bad_id`; a `tip` or a text past 4,096 bytes, or
a shape of more than 4,096 points, `too_large`. A drawing holds at most 10,000 shapes, its groups and the shapes they
hold counted, and 100,000 points, each line counting 2, each polyline, polygon and curve its points, each group none
and each other shape 1; past either it is `too_large` ([limits](#content-and-limits)). The drawings one call carries
hold no more together, as its tables share their cells; one named by its hash keeps its own.

The canvas makes a drawing ready once, as it loads a content: it flattens its arcs and curves into points fine enough
for the size it is drawn at, coarser where the drawing would be drawn with more than 250,000 points, its given points
and those its arcs, circles, rounded corners and curves are cut into together, and it cuts the fills that are not
convex into triangles; a frame only places it and paints it, and a still drawing asks for no frame of its own. A
drawing's `do` runs as the person clicks it. Each `send` its actions record carries `point`, where the press fell, in
the drawing's units, rounded to 0.001, and `shape`, the id of the topmost shape with an `id` under the press, its fill
counted, and its stroke within a few points of its line; a shape without an id counts as the innermost group round it
that has one, and a shape with neither lets the press through to the shapes under it ([Events](#events)). So a click
names the shape the person picked. While the pointer is over a shape with a `tip`, its words show beside it, the
topmost shape's. A chord box, C major, whose dots name their strings, and a circle of fifths, each key a band:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "song", "item": {"id": "chord", "title": "C major", "do": [{"send": "picked"}], "content": {"kind": "draw", "view": [0, 0, 100, 130], "size": [200, 260], "shapes": [{"text": "C", "at": [50, 12], "size": 18}, {"line": [15, 30, 85, 30], "stroke_width": 4}, {"group": [{"line": [15, 30, 15, 118]}, {"line": [29, 30, 29, 118]}, {"line": [43, 30, 43, 118]}, {"line": [57, 30, 57, 118]}, {"line": [71, 30, 71, 118]}, {"line": [85, 30, 85, 118]}], "stroke": "gray"}, {"group": [{"line": [15, 52, 85, 52]}, {"line": [15, 74, 85, 74]}, {"line": [15, 96, 85, 96]}, {"line": [15, 118, 85, 118]}], "stroke": "gray"}, {"group": [{"id": "a3", "circle": [29, 85, 6], "tip": "A string, third fret: C"}, {"id": "d2", "circle": [43, 63, 6], "tip": "D string, second fret: E"}, {"id": "b1", "circle": [71, 41, 6], "tip": "B string, first fret: C"}], "fill": "blue"}]}}}}
{"ok": true, "result": {"board": "song", "item": "chord", "revision": 2, "replaced": false}}
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "song", "item": {"id": "fifths", "title": "Circle of fifths", "do": [{"send": "key"}], "content": {"kind": "draw", "view": [-130, -130, 260, 260], "size": [300, 300], "shapes": [{"group": [{"arc": [0, 0, 100, -105, -75], "inner": 62, "id": "c", "fill": "orange", "tip": "C major, no sharps or flats"}, {"arc": [0, 0, 100, -75, -45], "inner": 62, "id": "g", "fill": "blue", "tip": "G major, 1 sharp"}, {"arc": [0, 0, 100, -45, -15], "inner": 62, "id": "d", "fill": "blue", "tip": "D major, 2 sharps"}, {"arc": [0, 0, 100, -15, 15], "inner": 62, "id": "a", "fill": "blue", "tip": "A major, 3 sharps"}, {"arc": [0, 0, 100, 15, 45], "inner": 62, "id": "e", "fill": "blue", "tip": "E major, 4 sharps"}, {"arc": [0, 0, 100, 45, 75], "inner": 62, "id": "b", "fill": "blue", "tip": "B major, 5 sharps"}, {"arc": [0, 0, 100, 75, 105], "inner": 62, "id": "f-sharp", "fill": "blue", "tip": "F# major, 6 sharps"}, {"arc": [0, 0, 100, 105, 135], "inner": 62, "id": "d-flat", "fill": "blue", "tip": "Db major, 5 flats"}, {"arc": [0, 0, 100, 135, 165], "inner": 62, "id": "a-flat", "fill": "blue", "tip": "Ab major, 4 flats"}, {"arc": [0, 0, 100, 165, 195], "inner": 62, "id": "e-flat", "fill": "blue", "tip": "Eb major, 3 flats"}, {"arc": [0, 0, 100, 195, 225], "inner": 62, "id": "b-flat", "fill": "blue", "tip": "Bb major, 2 flats"}, {"arc": [0, 0, 100, 225, 255], "inner": 62, "id": "f", "fill": "blue", "tip": "F major, 1 flat"}], "stroke": "gray", "stroke_width": 1}, {"group": [{"text": "C", "at": [0, -114], "size": 16}, {"text": "G", "at": [57, -98.7], "size": 16}, {"text": "D", "at": [98.7, -57], "size": 16}, {"text": "A", "at": [114, 0], "size": 16}, {"text": "E", "at": [98.7, 57], "size": 16}, {"text": "B", "at": [57, 98.7], "size": 16}, {"text": "F#", "at": [0, 114], "size": 16}, {"text": "Db", "at": [-57, 98.7], "size": 16}, {"text": "Ab", "at": [-98.7, 57], "size": 16}, {"text": "Eb", "at": [-114, 0], "size": 16}, {"text": "Bb", "at": [-98.7, -57], "size": 16}, {"text": "F", "at": [-57, -98.7], "size": 16}]}]}}}}
{"ok": true, "result": {"board": "song", "item": "fifths", "revision": 3, "replaced": false}}
```

### Sound

Since 0.1.0. A `sound` item shows a button, "Play", that plays it, or "Stop" while it plays, its `label`, and its
length as m:ss.s. It plays a tone the canvas makes, or a file the canvas's store holds, named by its `hash`: a WAV, its
samples PCM of 8, 16, 24 or 32 bits or 32-bit floats, or an OGG Vorbis, kept first with [content_put](#content_put), or
past 16 MiB, up to 256 MiB, with [content_part](#content_part). A sound that plays holds its file in memory, one copy
that every sound playing the file shares: a WAV of 256 MiB, some 25 minutes of CD audio, holds 256 MiB while any
sound plays it, however many do. The canvas reads the file on a thread of its own as the first of them starts, so a
sound of a large file may start a little late, while every other sound and every clock's cue keeps its time.
`canvas item put <board> <item> --kind sound --file chime.wav` does both, and a document's sound may name its file as
an image does, with its `label`, `loop` and `volume` beside it. The canvas reads the file's format, length, sample rate
and channels as the item is put, and decodes its first sample with the decoder that plays it, which must read the
sample rate and the channels the header says: a file that does not read or decode, or that plays longer than 86,400
seconds, a day, is `bad_content`. It decodes the rest as it plays, from the bytes in memory. A tone's peak, at a
`volume` of 1, is half of full scale, and it fades in and out over 5 ms; a click is a sine that rises in half a
millisecond and dies away, with no fade at its end.

A sound may instead be a synth's note (canvas #65), where the canvas was built with its `audio` feature: `synth`, a
symbios-audio patch, `{"patch": {"seed": 0, "graph": {"nodes": [...], "output": 0}}}`, as that crate writes an
`AudioPatch`, at most 65,536 bytes, played at `note`, a MIDI note number from 0 to 127, 60 for the patch's own pitch;
held for `secs`, 0.01 to 30, 1 when not given; let go to ring for `release`, 0 to 10, 0 when not given; at `velocity`, 0
to 1, 1 when not given. The canvas reads the patch as the item is put, bounded as symbios-audio bounds a patch from
elsewhere, and a patch that is no graph to bake is `bad_content`. It bakes the note in the background, on the threads
that grow a scene's Symbios content, retuned so that its length stays whatever its pitch, its last 5 ms faded out, at 48
kHz in one channel, and plays it as it plays a file. Each of its numbers may be the name of a number of the board's
state, held to its range: a play takes the note its values ask for as it plays, waiting for the bake if it is not done,
a change of a value bakes the note again, and a sound that plays goes on as it was baked. A play a clock's cue places
ahead of its beat takes the values as it is placed. Its item shows the length of the note its values ask for as they
stand, where [board_get](#board_get)'s `secs` gives it at its fields' defaults. In a document, `file` in place of
`patch` names a file the command line reads.

Nothing sounds on a board before the person allows sound there, by their own direct press: of a sound's button, of a
button or another item whose `do` or link plays a sound, of a key the board binds to actions that play one, or of
"Allow sound here". On a canvas started for tests the [stand_in](#stand_in) counts as the person. Nothing else allows
it. A `when` never does, whatever set it off, the person's own change of a value included, nor does a clock's cue or
an agent's request: a play that runs from one of them before then makes no sound and is not kept to play later, and
the board shows "This board tried to play a sound." under its title, with the button "Allow sound here", until sound
is allowed on it; in the full view, as a band at the top of the window. Once sound is allowed on a board, a `when` or
a cue plays there as any list of actions does. The person's consent holds until the canvas ends: after a restart
nothing sounds on the board until they allow it again, and a board that is removed forgets it. The settings file can
allow every board: `symbios-canvas/settings.json` in `XDG_CONFIG_HOME`, or in `~/.config`, read once as the canvas
starts, as `{"sound": "allowed"}`. `"board by board"`, or no file, leaves it to the person; other keys are passed
over, and a file that does not read leaves sound board by board, and the canvas's log says why. The settings file is
the person's: the canvas writes it only from the person's own change in the window's "Chimes" menu (below), and an
agent never writes it or changes it.

A press of its button plays the sound from its start, or stops it while it plays; a `sound` action plays, stops or
flips it ([Actions](#actions)), and a cue's play sounds on its beat (below). A sound played while it plays starts
again from its start, and one with `loop` plays until it is stopped. Each item plays once at a time, and at most 32
sounds play at once in the canvas, its boards together: a sound that starts past that stops the one that started first.
A sound stops when its item no longer plays it: when the item is removed, is put as another kind, or is put with
another `hash`, `tone` or `loop`; and when its board is removed. Any other change of the item, such as its title, its
label or its `do`, keeps it playing, and a new `volume` applies to it as it plays. `sounding` reads whether it plays
([Live properties](#live-properties)), and [board_get](#board_get) says which play.

A change that removes a sound item, or puts an item of another kind under its id, while anything of the board still
names it, by a `sound` action of an item's `do` or link, of a key, of a `when` or of a cue, or by a `sounding` in an
expression, is `bad_document` at that change, and says what names it: a patch's `remove` or `put`, an
[item_remove](#item_remove), or an [item_put](#item_put). Take away what names it first, as for a name of the state
([board_patch](#board_patch)).

Since 0.1.0 (canvas #55), a cue's play sounds on its beat's instant, whatever the frames do. While a clock plays on a
board where sound is allowed, the canvas places the plays of its cues on the sound device ahead of their beats, up to a
quarter of a second ahead, each at its beat's instant worked out from the clock's start and tempo, and the device starts
it at the sample of that instant: a window minimized, or a frame that comes late, moves no click. The canvas follows the
device's own clock by a line through the instants it is asked for samples, smoothed over seconds, so that one late
request does not move it. The cue's other actions still run in the frame, and a play placed counts as the cue's from its
beat on, as one started in a frame does: `sounding` reads it from the frame its beat comes in. What is placed and has
not started yet is taken back when its clock pauses, is sought, changes its tempo, or is declared anew, as by a changed
loop; when its item no longer plays the same sound, or is removed; when its board is removed; and when a `sound` action
stops the item; it is placed again from where the clock then stands. What the device has computed is committed: a play
whose instant falls before the instant up to which the device has computed its samples, about a request of the device
ahead of now, is in its buffer already, and is never taken back to be placed again, so that a change of tempo or a stop
just before a beat sounds it once, on its instant; a pause, a seek, or its item or its board gone still cut it. Lateness
is judged as the canvas places a play: one placed no more than 20 ms, about a frame, after its beat is never dropped,
and starts at its own sample, or at the first sample of the device's next request when the device has computed that
sample already; a beat the canvas reaches later than that, too late to place at all, as after a stall of the canvas, is
not placed, and plays in its frame, heard late. A slow open of the device makes the first beat late: when the device
has to open first, which takes up to about a tenth of a second, the first beat is heard late by the time it took, and of
the beats that came due while it opened, only the newest sounds, at once, the older ones dropped, so that they are
never summed into one; the canvas's log counts them. A cue's play placed at the very instant its item started, as when
a press plays a click and starts the clock whose first beat plays it, is that sound, and does not sound twice. On a
board where sound is not allowed nothing is placed: a cue's play there makes no sound, and the
board asks, as above. A canvas started for tests places its plays on its silent output, whose log says each play it was
asked for, with its instant.

The canvas opens the machine's default sound device at the first play it allows, off the frame, and closes it after a
minute with nothing playing or placed; [status](#status) says how it stands. A device that does not open plays nothing,
the log says why once, and the next play tries again; the sound's time, and its `sounding`, run all the same. A canvas
started for tests opens no device: it plays silently, and keeps each sound's time as if it played. A chime, and a button
that plays it:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "song", "item": {"id": "chime", "content": {"kind": "sound", "label": "Chime", "tone": {"shape": "sine", "hz": 880, "secs": 0.5}, "volume": 0.5}}}}
{"ok": true, "result": {"board": "song", "item": "chime", "revision": 2, "replaced": false}}
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "song", "item": {"id": "ring", "content": {"kind": "button", "label": "Ring"}, "do": [{"sound": "chime", "transport": "play"}]}}}
{"ok": true, "result": {"board": "song", "item": "ring", "revision": 3, "replaced": false}}
```

Since 0.1.0 (canvas #31), the canvas has chimes of its own: a short sound as an agent's request asks for the person,
each kind off until the person turns it on. `board`, "A new board", plays as an agent's request makes a board its
session did not have, a [board_new](#board_new) that answers `created` or a [board_apply](#board_apply) that makes one:
two notes rising a fourth, E5 then A5. `show`, "A board brought to you", plays as an agent's request brings a board to
the front and marks its tab, a [board_show](#board_show), or an apply or a patch with `show`, as `canvas ask --show`
sends one: three notes rising, C5, E5 and G5. `chat`, "A line in a chat", plays as an agent says a line in a feed with
[say](#say): one note, A5. Each note is a sine of 90 ms with a tone's fades, the next 30 ms after it, at a gain of 0.5,
a quarter of full scale at its peak. A change of a board makes none: an agent may change a board many times a second,
and the marked tab of a `board_show` is how it says "look". Only an agent's request sets one off, never the person, the
stand-in, a clock's cue or a `when`. A chime is the person's own choice, so it needs no consent: it plays on every
board, is no board's sound, with no item and no `sounding`, and allows no sound on a board. It opens the device as a
sound does, and the quiet minute runs from its end; on a canvas started for tests the silent output records it, its
notes in the log.

A chime is passed over, and never played later: while the person types in the canvas, a key pressed in one of its fields
in the last two seconds; for a board the person looks at, in front in the window that has the keyboard focus as the
request comes; and within two seconds of the last chime that played, of any kind, so that an agent that makes ten boards
at once makes one. Of the chimes the calls of one frame ask for, one plays, `show` before `chat` before `board`, and the
others are passed over. The rules are judged as the code does, once a frame: the chime rings as the canvas finishes
answering the frame's calls, before that frame's own input is read, so that a key the person types in that frame passes
over chimes from the next frame on; whether a board is looked at is judged as each request comes. [status](#status)
counts those that played and those passed over in `sound`'s `chimes`, and [describe](#describe) lists the kinds. No
event says that a chime played: it is the person's, not the agent's.

The person turns each kind on and off in the window's "Chimes" menu, at the right end of the tab bar left of "Full
view", and at the top of the window while it has no board: a check box for each kind, with its words, and a "Play"
button beside each that plays it, even while it is off. A change takes effect at once, and is written to the settings
file as its `chimes`, the kinds turned on, such as `{"chimes": ["board", "show", "chat"]}`: the canvas reads the file
anew, adds that one kind to its `chimes` or takes it away, keeps every other entry of the list, a kind it does not know
included, and every other key with its value, and takes the kinds it knows on that list as the kinds turned on. It
writes the keys in the order of their names to a file of its own beside the settings file and moves it onto it, so that
a reader finds the old file or the new one whole. It never replaces what the file is: a symbolic link stays a link and
its target is written, an existing file keeps its mode, and a new one is owner-only in an owner-only directory. A file
that does not read, whose `chimes` is not a list of names, that its owner's mode bits keep from being written, that has
more than one hard link, or whose directory cannot be written, is left as it is: the menu says why, and the change holds
until the canvas ends. The canvas reads `chimes` as it starts: left out, or `[]`, it turns none on, and a kind the
canvas does not know is passed over, and the canvas's log says so.

### 3D views

A `scene` item is a 3D view (canvas #22, in the making): nodes placed in metres, y up, right-handed, as glTF's, seen
through an orbit camera and drawn in a panel of its own. Each node is an object of exactly one geometry key:

- `model`: the hash of a GLB, or of a glTF, that the store holds. In a document, `file` in its place, the path of one,
  which the command line puts first, with the files beside a glTF that it names.
- `box`: `[w, h, d]`, its sides along x, y and z, each above 0, centred on the node's origin.
- `sphere`: its radius, above 0.
- `cylinder`: `[r, h]`, its radius and its height along y.
- `cone`: `[r, h]`, the radius of its base and its height along y, its tip up.
- `plane`: `[w, d]`, its sides along x and z, facing up.
- `light`: `sun`, a light from far away, its rays all one way; `point`, a light from a point every way; or `spot`, a
  light from a point in a cone. Lights show nothing themselves.
- `group`: nodes, placed by the group's `move`, `turn` and `scale`, inside it. Groups go at most 16 deep.
- `avatar`: since 0.1.0 (M6, canvas #27), a body of symbios-avatar standing on the node's origin, facing +z:
  `{"seed": 7, "archetype": "humanoid"}`, rolled from a seed as a `humanoid`, a `quadruped` or a `winged` body, or
  `{"record": {...}}`, a record as symbios-avatar writes it; with `face`, the expression it rests in, `neutral`,
  `happy`, `sad`, `angry` or `surprised`, and `pose`, `{"name": "Greeting", "at": 0.5}`, a gesture of its body held at a
  point from 0 to 1. Its `animation` plays `idle`, `walk` (on the spot), `talk` or a gesture of its body, round and
  round on a clock of the board.
- `plant`: since 0.1.0 (canvas #28), an L-system as symbios reads it, grown on the node's origin, y up, and drawn by a
  3D turtle as tubes, `F` a step long: `{"source": "#define a 25\nomega: X\nX -> F[+(a)X][-(a)X]F X\nF -> F F",
  "steps": 4}`. A module's name is a word: `F F` is two steps, and `FF` a module of its own, which draws nothing. It
  takes `seed`, `define`, numbers over its `#define`s by their names, `angle` in degrees, `step` and `width` in metres
  over the turtle's own, and `colors`, one for each material its `,` names, a bark and leaf palette when not given.
  Its `source` is read a line at a time, as Overlands reads one: a blank line or a `//` comment skipped, a line that
  starts with `#` a directive, one that starts with `omega:` the axiom, and any other a rule, so that a line that is
  no rule is `bad_content` on its own line.
  It grows as an Overlands L-system grows (canvas #69): a step at a time, its clock a step on after each, so that a
  rule's `age` counts the steps since its module was last rewritten, within 1,048,576 modules; then, where it gives
  `finalization`, `#define`s and rules a line each, once more by those rules alone, the source's cleared with the
  symbols they ignore, its `omega:` lines skipped and a blank one none. `define` sets the finalization's own
  `#define`s too. Each step bends toward `tropism`, `[x, y, z]`, each -1,000 to 1,000, by `elasticity`, -1,000 to
  1,000, 0 when not given: it turns `elasticity` times the length of the cross product of its heading and
  `tropism`, in radians, and not at all at or under 0. Its `step`, the length of an `F` that gives none, and its
  first `width` are drawn at no less than 0.001 m; an `F` or a `!` that gives a number is drawn as it gives it.
  Each segment is of the material in force where it starts, a branch's first segment of the one at its `[`, so that
  `,(1) f(0)` in a branch starts a tube of material 1. A prop, `~`, draws a shape where the turtle stands, turned as it
  is turned and of the material in force there (canvas #67): `props`, `{"1": "sphere"}`, gives the shape of each prop
  number, the first number a `~` gives, 0 when it gives none, at most 16; `leaf`, a card 0.5 m wide and 0.8 m long up
  the turtle's heading, `twig`, one 0.7 by 1, `sphere`, of 0.2 m radius, `cone`, `cylinder` or `cube`, Overlands' six
  of Overlands' sizes, and a leaf for a number it does not give. `~(n, s)` scales it `s` times, `~(n, x, y, z)` along
  each axis, a negative number mirroring it, and `prop_scale`, 0 to 1,000, 1 when not given, all of them. The names
  Overlands writes, `Leaf` or `Sphere`, are read too. So an Overlands L-system goes in field by field: its
  `source_code` as `source`, `finalization_code` as `finalization`, `iterations` as `steps`, `prop_mappings` as
  `props`, its `seed` as a number, at most 2^53 - 1, where its record writes the digits as a string, and its `angle`,
  `step`, `width`, `elasticity`, `tropism` and `prop_scale` each divided by 10,000, as its record writes those numbers
  10,000 times over. Its `materials` and `mesh_resolution` have no field here: `colors` colours a plant's materials,
  and its tubes have 8 sides.
- `building`: since 0.1.0 (canvas #28), a CGA shape grammar as symbios-shape reads it, a statement a line, derived on a
  lot centred on the node's origin: `{"rules": "Lot --> Extrude(9) Comp(Faces) { Top: Roof | Side: Wall }", "lot": [12,
  8]}`, with `start`, the rule it starts from, `Lot` when not given, `seed`, and `attr`, numbers over its `attr`s.
- `terrain`: since 0.1.0 (canvas #29), a grid of heights centred on the node's origin: `{"heights": [[0, 1], [1,
  2]]}`, rows along z of heights in metres, or generated, `{"size": 129, "height": 4, "noise": "fbm", "seed": 3}`,
  its noise `fbm`, `diamond` or `voronoi`, with `erosion`, drops of rain, and `thermal`, passes of loose ground; and
  `spacing`, the metres between its samples, 0.25 when not given.

A grown node, its avatar, plant, building or terrain, is made in the background by its Symbios engine, at most 16 a
scene, where the canvas was built with the engine's feature: one it lacks is `bad_content`, and `describe`'s `lacks`
names what it lacks. A grammar or a record is read as the item is put, and one that does not read is `bad_content` at
its place. A view shows "loading" until its grown nodes first grow, and a failure, an engine's refusal or past
1,000,000 triangles for a node or 4,000,000 for a scene's grown nodes together, as a model's failure to load shows. A
plant, a building, a terrain and a solid take `texture` (canvas #29), a symbios-texture generator's maps on their
surface, white under the node's `color`: `{"config": {"$type": "Brick"}, "seed": 7, "size": 512, "repeat": 4}`, the
generator's own fields over its defaults, at most 16 textures a scene. Each number of a grown node and of a texture but
a `size` is a number or the name of a number of the board's state: a change of it grows the node again in the
background, and the old one shows until the new one is there. In a document, `file` in place of a plant's `source`, a
building's `rules`, an avatar's `record` or a texture's `config` names a file the command line reads into it.

Every node takes `id`, unique in the item, groups included; `move`, `[x, y, z]`; `turn`, degrees, a number about y or
`[x, y, z]` applied about the parent's x, then y, then z; and `scale`, a number or `[sx, sy, sz]`. A solid takes
`color`, a name the canvas shades for its theme or `#rrggbb`, a light grey when not given; `roughness`, 0, a mirror, to
1, matte, 0.5 when not given; `metallic`, 0 to 1; and `unlit`, `true` to draw its colour as it is. A light takes
`color`, a name's light shade whatever the theme, white when not given; `strength`, a factor of the neutral light of its
kind, at least 0, 1 when not given; `range`, how far a point or a spot light reaches in metres, 20 when not given;
`angle`, the degrees from a spot light's axis to its cone's edge, above 0 to 90, 30 when not given; `aim`, the point a
sun or a spot light shines at from where it stands, in place of its `turn`; and `shadows`, `true` when not given for a
sun, `false` for the others. A sun without `aim` shines from where the neutral sun does, a spot light straight down,
each turned by its `turn`. A model takes `lights`, which loads the model's own lights, its `KHR_lights_punctual`
lights that the scene it shows holds: `true` loads them casting no shadows, and `{"shadows": true}` casting shadows;
left out or `false`, none load. They light the scene as Bevy converts them, a range of 20 metres when the file gives
none, and a sun's shadows fit the scene as the scene's own suns' do. A model's cameras never load. A node with no
geometry key, two, or a field no node takes does not read; a field its
geometry does not take is `bad_content` at its place, such as `items[1].content.nodes[3].range`.

A scene that holds no light is lit by the neutral sun, from yaw -30 and 50 degrees up, which casts shadows; any light
node takes its place, and so does a model node whose lights load and whose model holds one. Its ambient light, `ambient`, a factor of the neutral one, and its `ground`, a quiet disc under
what it shows that receives shadows and casts none, stay until it sets them to 0 or `false`. The ground lies at the
lowest y of the scene's bounds, under their centre, four times their radius, unless it gives its own `color`, `y` or
`radius`. It is drawn a thousandth of the radius round the bounds under its height, so that what lies at its height,
such as a plane at the scene's lowest point, is drawn over it at every slant; a click there hits that, and one on the
ground gives its height. The bounds take in models and solids, not lights or the ground, and frame a camera the scene
leaves out. A sun's shadows fit the scene's size, so that a model of 10 cm and a scene of 100 m cast shadows alike. With
`tonemapping` true, as when not given, colours are drawn as natural light is, which keeps bright light from clipping and
draws a colour a few steps off what it gives; `false` draws each colour exactly as given, for diagrams, best with
`unlit` solids or soft light. A scene holds at most 10 suns and 64 point and spot lights, and a board at most 16 scenes.
At most 4 of a scene's point and spot lights cast shadows, and 8 of a board's, its scenes together: each takes a shadow
map of its own, in one texture for all the views the canvas draws in a frame. Suns are not counted. A model's lights
that load count with the scene's own, each model's for each node that shows it, and cast shadows as its node says. A
node's scale, its own times its groups', is 0.000001 to 1,000,000 in magnitude along each axis: a negative one mirrors
it, and a zero one, which would leave a light no way to shine, is `bad_content` at its place. A scene draws at most
10,000,000 triangles, each model's for each node that shows it, and a board's scenes 20,000,000 together; a board's
models, each distinct model once, take at most 2 GiB as the canvas reads them, and their images hold at most 100,000,000
pixels. Past these, the scene that takes the board past them is `too_large`.

A model is read as it is put, every scene and node of its file, as the canvas's loader builds them all, whichever scene
the canvas shows. Its file, a GLB or a `.gltf`, holds at most 256 MiB, put in parts past 16 MiB
([content_part](#content_part)), and its JSON, a `.gltf` or a GLB's JSON chunk, at most 16 MiB, which is checked before
the JSON is read, as JSON costs many times its size as it is read. Its lists are counted before it is read, at most 16
scenes, 10,000 nodes, 10,000 meshes and 10,000 primitives in them together, 1,000 materials, 65,536 accessors and as
many buffer views, and 1,024 of each other list; its nodes are trees, as glTF asks, each node the child of at most one
node and nested at most 64 deep; and all its scenes spawn at most 10,000 entities together, a node, a mesh's primitive
or a light each. Its facts are those of the scene the canvas shows.

What the loader reads beyond the meshes is checked too, so that a model the canvas keeps is one it loads. Its lights
are of a type glTF names, of an intensity at least 0 and a range above 0, a spot light's cone within 0 to 90 degrees
and its inner angle below its outer one, and each light a node names is one of them. Its animations' channels and
samplers are at most 65,536 each, all its animations together, each channel naming a sampler, a node and a property
of the model, its times floats and its values of the type glTF gives the property, held in the file. A primitive has
at most 256 morph targets, each with positions, of at most 466,033 vertices, and a mesh at most 256 default weights;
the model's morph targets take at most 128 MiB, 48 bytes a vertex a target. The bytes the canvas reads the model
into, at most 1 GiB, count its accessors, a GLB's binary chunk, which the loader holds beside them, its files, its
morph targets, its animations' keyframes and the path of names the loader builds to each node of its scenes.

A glTF's buffers and images are inside it as `data:` URIs, or files of the store, each a content of up to 256 MiB put
with `content_put`, or in parts with `content_part` past 16 MiB, and named in the glTF's `uri` by its store name: the
content's hash and the extension of its use, `<hash>.bin` for a buffer, and `<hash>.png` or `<hash>.jpg` for an image,
as the image is a PNG or a JPEG. Any other URI, a path or a URL, is `bad_content`. The canvas reads the files as it
reads the model, one at a time: a name the store lacks is `bad_content` at its place, such as `buffers[0]`, with the
hint to put the file first; a buffer's file holds at least its `byteLength`; and an image's file is a PNG or a JPEG as
its name says, within an image's caps, as an image inside the model is. Of an image the put reads its header only: one
whose rest does not decode fails as the view loads the model, and the view then says on its patch, in a line or two,
which of the model's files failed, such as one of its images, a PNG, while the canvas's log has the whole error. The
files' bytes count with the model's accessors, at most 1 GiB together a model and 2 GiB a board, and their images'
pixels with the model's. The command line does this for a `.gltf` with its files beside it: it reads each file the
`.gltf` names, percent-decoded, from the `.gltf`'s folder or a subfolder, refusing a URL, an absolute path, a `..`
segment, a backslash and an empty path, and a link that leads the file's real path out of the folder's, puts each file
once, and writes its store name in place of its path.

A known limit of images in files: the canvas loads an image file of the store once, by its name, with the colour space
and the sampler of the first texture that asks for it, and a later texture that asks for it with others gets the same
image (Bevy 0.20, issue 11111). So two textures that show one image file in other ways, one as a base colour and one
as a normal map, or with other samplers, draw with the first one's, in one model or in two, as the store keeps equal
bytes as one file. An image inside the model, in a buffer view or a `data:` URI, is decoded for each texture. To show
one picture in two ways, pack the model into one GLB, or give each use a file of its own.

Each of the camera's `yaw`, `pitch`, `distance` and each element of its `target` is a number, where the camera starts,
or the name of a number the board's state declares, which the camera follows both ways, as a slider follows its `value`.
The view shows the camera the values say, and the person's hand sets them as the person's change, with no event, as a
slider's move does: an orbit, a drag; a pan, a right or Shift drag, which moves the target in the plane of the view; and
a zoom, Ctrl and the wheel, or a pinch. The plain wheel scrolls the board over a view, as over any item, until the
person presses on the view; from then on it zooms the view until the pointer leaves it. Once Tab reaches the view, the
arrows orbit, Shift and the arrows pan, `+` and `-` zoom and Home goes back; the board's own keys run while the view
does not have the keyboard. The yaw the person sets is wrapped to -180 to 180, the pitch is held within -89 to 89 and
the distance above 0; a named pitch or distance out of its range is drawn held within it, and stays as it is until the
person moves it. A double-click, or Home, brings the camera back to where it starts: a named value to its starting
value, a person's change like any other. An agent reads where the person turned the view with `state_get`, sets it with
`state_set`, and draws it from elsewhere with `snapshot`'s `state`, which moves no view of the person's. Two views that
name the same values turn together, in the same frame: a before and after side by side, or a plan and a perspective. The
person's turn of a camera given as numbers, or left out, is the window's own, kept while the camera stays as it was put,
never written to disk and never read back; an agent that wants to know where the person looked names values.
`orbit: false` keeps the person's hand off the camera. A name the state does not declare is `no_such_state` at its
place, such as `items[2].content.camera.yaw`, one of another type than a number is `bad_document`, and no change
declares a name no more, or gives it another type, while a scene names it.

Since 0.1.0 (canvas #23), a click on a view picks a point of its scene. A press and release within egui's click
threshold is a click, and a drag past it turns the camera, as before; a double-click brings the camera home and runs the
`do` once, for its first click. On a view whose `orbit` is not `false`, the view itself takes the click, so a click on
the item's title or caption runs nothing; with `orbit` `false`, a click anywhere on the item runs the `do`, on the view
with its point. The click casts a ray from the camera through the spot clicked, and the nearest surface it hits is the
point picked, from the sides of its faces the view draws: a solid's or the ground's front faces, as their back faces are
culled; a model's front faces where its glTF material is single-sided, glTF's default, so that a view from inside a
closed model picks nothing of it, as it shows nothing of it, and both sides where the material is double-sided. Each
model is picked as it stands at rest, before any animation, and its triangles are hit however small, at any scale. On
an item with a `do`,
the `send` it runs carries `point`, `[x, y, z]`, where the click fell in the scene's metres; `node`, the id of the
innermost node with an `id` round the surface hit, a solid or a model itself or a group round it; `at`, the point in
that node's own space, its `move`, `turn` and `scale` undone; `normal`, the surface's normal in the scene's space,
facing the camera, of length 1; and `mesh`, the glTF mesh's name, when a model's mesh was hit and its file names it.
Each number is rounded to 0.001. The ground is a surface without a node: a click on it carries `point` and `normal`
alone, so that an agent can place something where the person clicked. A click on the background, hitting nothing,
runs the `do` without a point, as a click beside an image does, and so does a click while the view's models load.
Without a `do`, a press on a view does only what it did before. The panel of notes picks a point too: the person's next
note goes to the node and the point hit ([Notes](#notes)).

A note at a point of a scene, the person's or an agent's ([note_add](#note_add)), is a numbered pin over the view where
the point shows through its camera, as an image's pin is. It hides while the point is off the view or behind the
camera, and while a surface stands in front of it, nearer the camera by more than 0.5% of its distance, and shows again
as the camera turns. Pins are placed in the frames the view renders, which it does only while something in it moves,
so they rest with it. A model of many triangles, 512 or more in a mesh, is picked through a hierarchy of boxes over
them, which the canvas builds once for each model it loads, away from the window's frames: about 0.2 seconds and 23 MB
for a terrain of 1.6 million triangles, beside the 29 MB of the copy of its triangles that picking keeps. Until it is
there, a click still picks, and the view's pins wait, hidden; once it is, a pin costs well under a millisecond as the
view turns. A [snapshot](#snapshot) draws them at its own camera, `state` and moments included, once they are placed.
A note whose node the scene no longer has, whose point lies where no place of the scene can stand, or on an item that
is no scene any more, shows as the item's note, in its badge, as an image's note past its pixels does.

```json
{"seq": 51, "time": 1765400060.25, "session": "s1", "board": "plan", "by": "person", "kind": "send", "payload": {"what": "spot", "values": {}, "item": "stand", "label": "The stand", "point": [0.12, 0.575, 0.0], "node": "ball", "normal": [0.4, 0.917, 0.0], "at": [0.12, 0.275, 0.0]}}
{"protocol": 1, "session": "s1", "request": {"command": "note_add", "board": "plan", "item": "stand", "at": [0.12, 0.275, 0.0], "node": "ball", "text": "Less shine on this side."}}
{"ok": true, "result": {"board": "plan", "note": 4}}
```

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "pair", "title": "Before and after", "state": {"yaw": 30, "pitch": 20}, "layout": {"row": [{"item": "before"}, {"item": "after"}]}, "items": [{"id": "before", "content": {"kind": "scene", "size": [320, 240], "nodes": [{"box": [1, 1, 1]}], "camera": {"yaw": "yaw", "pitch": "pitch"}}}, {"id": "after", "content": {"kind": "scene", "size": [320, 240], "nodes": [{"sphere": 0.6}], "camera": {"yaw": "yaw", "pitch": "pitch"}}}]}}
{"ok": true, "result": {"board": "pair", "revision": 1, "created": true, "changed": true}}
```

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "plan", "item": {"id": "stand", "title": "The stand", "content": {"kind": "scene", "size": [480, 320], "nodes": [{"id": "plinth", "box": [1.2, 0.1, 1.2], "move": [0, -0.05, 0], "color": "gray", "roughness": 0.8}, {"id": "ball", "sphere": 0.3, "move": [0, 0.3, 0], "color": "#c04020"}, {"id": "rig", "group": [{"light": "spot", "move": [2, 3, 2], "aim": [0, 0.3, 0], "strength": 2, "shadows": true}, {"light": "point", "move": [-2, 1, 0], "strength": 0.5, "color": "blue"}]}], "ambient": 0.5}}}}
{"ok": true, "result": {"board": "plan", "item": "stand", "revision": 4, "replaced": false}}
```

Since 0.1.0 (canvas #56), a scene moves. Each number of a node's `move`, `turn` and `scale`, and a light's `strength`,
is a number or the name of a number the board's state declares, as the camera's are: the node follows the value as it
changes, whoever changes it, a name that holds no number counting as 0, or as 1 for a scale or a strength. A value is
held to what a put lets the field give, as a track's keys are: a `move` and a `turn` within 1,000,000 either side, a
scale's size within 0.000001 to 1,000,000, its sign kept, so that 0 is the least scale, and a strength at least 0 and at
most 1,000,000; so is a track's value between its keys. Two views whose nodes name the same values move them together,
in the same frame, as their cameras turn together. A name the state does not declare is `no_such_state` at its place,
such as `items[1].content.nodes[0].move[2]`, one of another type than a number `bad_document`, and no change declares a
name no more, or gives it another type, while a node names it. A [track](#tracks-and-transitions) moves a node's `move`,
`turn` and `scale`, a light's `strength` and `color`, and the camera's `yaw`, `pitch`, `distance` and `target`, each
where the field gives numbers or is left out: one that names a value is the state's to move, and a track of it is
`bad_document` at the track's `property`. A camera field a track moves stands where the track puts it in each frame, in
place of the person's turn of it. What moves is placed again in the frame it moves, and its picking with it, which
carries the pins of notes at its points: nothing is loaded or read again, and a scene that stays still draws no frame.
The ground and the framing of a camera the scene leaves out stay where the scene was put.

A model, a solid or a group takes `do`, actions of its own, which a click on it, or on what it holds, runs in place of
the item's: the innermost node with a `do` round the surface hit runs its own, and its `send` carries what the item's
would; a click on another node, on the ground or on the background runs the item's. A node's `do` is checked as an
item's is, at its place, such as `items[1].content.nodes[2].do[0]`. With `drag` true, a node is the person's to move: a
press without Shift on it, or on what it holds, and a drag from there carry it in the horizontal plane through the point
pressed, and write where it stands into the three names of its `move`, `"move": ["x", "y", "z"]`, in metres of its
parent's space, rounded to 0.001, as the pointer goes and once more as the button is let go, as the person's change,
with no event, as a slider's move does. The drag follows the pointer past the view's edge, as the camera would see the
spot there, and writes once more wherever the button is let go. Where the ray from the camera through the pointer meets
the plane nowhere ahead, as above the horizon, or past what the camera draws, a hundred times its distance from its
target and at least 1,000 m, or where a number it would write is past 1,000,000 metres, the node stays where it last
stood. Such a drag turns no camera, and one that starts anywhere else, or while the view's models load, turns it as
before. A node that gives `do` or `drag` gives an `id`, and one that gives `drag` its `move` as three names; otherwise
it is `bad_content` at its place. A light takes neither.

A model node takes `animation`, `{"name": "Walk", "clock": "walk"}`: its model's animation of that name, posed at its
clock's position, the beats taken as seconds, round the animation's length, so that a clock at a tempo of 60 plays it at
its own speed, a running clock plays it again and again, a paused clock holds it and a seek moves it, and a
[snapshot](#snapshot)'s moments pose it at theirs. The name is one of the model's `animation_names`, which
[board_get](#board_get) gives among its facts in the file's order, an animation without a name as an empty string, which
no node names: another is `bad_content` at the node's `animation.name`, and a clock the document does not declare
`no_such_clock` at its `animation.clock`. The node's model plays it on every node of its scene that the animation moves,
and a model that shows the same file twice plays each as its own node says. The model's file is read once, its
animations with it, and a view shows its picture, and a snapshot takes it, once they are there. The picking and the
bounds take the model at rest, so that a click on a part the animation has carried away picks where the part stood.
And while nodes move, a click and the pins of notes take them where they stood a frame before the picture shows them,
in the window; a snapshot waits for its scenes to settle, and is not affected.

A camera that flies round a stand as a clock runs, a ball the person drags across the floor, and a lamp that breathes
with the same clock:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "flight", "title": "Round the stand", "state": {"x": 0.5, "y": 0.3, "z": 0}, "clocks": {"flight": {"tempo": 60, "loop": [0, 8]}}, "items": [{"id": "play", "content": {"kind": "transport", "label": "Flight", "clock": "flight"}}, {"id": "stand", "content": {"kind": "scene", "size": [480, 320], "nodes": [{"id": "plinth", "box": [2, 0.1, 2], "move": [0, -0.05, 0], "color": "gray"}, {"id": "ball", "sphere": 0.3, "move": ["x", "y", "z"], "color": "#c04020", "drag": true, "do": [{"send": "ball"}]}, {"id": "lamp", "light": "point", "move": [0, 2, 0], "color": "orange"}], "camera": {"distance": 5, "target": [0, 0.3, 0]}}}], "tracks": [{"clock": "flight", "item": "stand", "property": "yaw", "keys": [[0, -180], [8, 180]]}, {"clock": "flight", "item": "stand", "property": "pitch", "keys": [[0, 15], [4, 45], [8, 15]], "ease": "in_out"}, {"clock": "flight", "item": "stand", "shape": "lamp", "property": "strength", "keys": [[0, 0.5], [4, 2], [8, 0.5]]}]}}
{"ok": true, "result": {"board": "flight", "revision": 1, "created": true, "changed": true}}
```

## Layouts

A board's layout is a tree of nodes whose leaves are items. Each node is an object with exactly one of `row`,
`column`, `item`, `pages`, `scroll` or `layers`, and may have a `weight`, an `id` and a `live` whose `shown` says
whether the node is drawn ([Live properties](#live-properties)):

```json
{"row": [{"item": "before"}, {"item": "after"}]}
{"column": [{"item": "intro"}, {"row": [{"item": "figure", "weight": 2}, {"item": "legend"}]}]}
```

| Node | What it is |
| --- | --- |
| `{"row": [<node>, ...]}` | Nodes side by side, left to right, which share the row's width by weight. |
| `{"column": [<node>, ...]}` | Nodes one under another, each the height its content needs. |
| `{"item": "<item>"}` | An item of the board, placed here. |
| `{"pages": [<node>, ...], "page": "<name>"}` | Nodes of which one shows at a time: the one whose index, from 0, the number `<name>` of the board's [state](#state) holds. A value below 0 shows the first page, one past the end the last, and a fraction the page below it. |
| `{"scroll": <node>}` | A region whose node scrolls inside it, up and down. |
| `{"layers": [<node>, ...]}` | Nodes drawn over one another in one place, each later one over those before it, the place as large as the largest of them, narrowed to the room it is drawn in when its nodes reach past it. |

A weight is the node's share of its row's width against its siblings' weights: 1 when it is not given. In a column,
each node takes the height its content needs, one under another, as a board scrolls and so has no height to share;
a column keeps its nodes' weights for when it has one. Items the layout does not name follow below it, in the order
they were put. A board without a layout shows its items in one column.

Turning a page is setting its value, with [state_set](#state_set). The name a `pages` node gives in `page` must be
one the board's state declares, with a number as its starting value: a document is checked as a whole, as for a
control's value ([Items](#items)), and a `layout_set` or a patch's `layout` against the board's state as it stands
then. No change declares that name no more, nor gives it a starting value of another type, while the layout turns on
it ([board_patch](#board_patch)).

A board whose layout holds a `scroll` node gives the layout's root the window's height below the board's heading,
when the root holds a `scroll` node that takes it with the values the board has: a column with a height gives the
nodes in it that hold a `scroll` node the height the others leave, shared by weight, while the others take the height
their content needs; and a row with a height is that tall, and gives the height to each of its nodes, of which those
that hold no `scroll` node keep the height of their content, at the top of the row. Such a node may be the `scroll`
node itself, or a column, row, pages or layers around one: a column and a row pass their height on, the page that
shows does, and a node of layers that fills their place does. A `scroll` node elsewhere, in a column with no height to
share, is as tall as its content, up to the window's height. So a feed scrolls between a header and a footer that
stay, and two feeds side by side in a row do as one does:

```json
{"column": [{"item": "header"}, {"scroll": {"column": [{"item": "post1"}, {"item": "post2"}, {"item": "post3"}]}, "id": "feed"}, {"item": "footer"}]}
```

Items the layout does not name follow below its root then. The board scrolls as a whole when what it shows is taller
than the window, so that nothing on it is out of reach: a root that takes no height, as on a page that holds no
`scroll` node, is as tall as its content; the parts that do not scroll may be taller than the window, and the
scrolling regions then have no height left; and items the layout does not name may follow. A
[snapshot](#snapshot) draws what the window draws: the page that shows, the board and each scrolling region from
its top.

A node in `layers` with neither `at` nor `size` fills their place, from its top left corner and across its width.
One may give `"at": [x, y]`, where its top left corner goes, in points from the top left of the layers' place, each
from 0 to 100,000, and `"size": [width, height]`, in points, each above 0 and at most 100,000, its content cut at its
edges; a node that gives only `at` is as large as its content, and one that gives only `size` starts at `[0, 0]`.
Layers whose nodes reach past the width of the room they are drawn in, as far as the farthest of each `at`'s x plus
its `size`'s width, are narrowed to it, keeping their shape, as an image too wide for its room is: each node's `at` and `size` are
scaled by the same factor, and a node with neither fills the narrowed place. So a composition of pictures, or a map
with pins at points of it, stays whole and in register in any window, and a [snapshot](#snapshot) lays it out as the
window does. What a node holds is laid out in its narrowed place as anywhere: an image or a drawing narrows with it,
and so do the 8 points the canvas leaves above each item, while words keep their font size. Layers within their room are never enlarged:

```json
{"layers": [{"item": "map"}, {"item": "pin", "at": [120, 40], "size": [24, 24]}]}
{"pages": [{"item": "title"}, {"item": "agenda"}, {"item": "summary"}], "page": "slide", "id": "deck"}
```

An `id` names the node among the layout's nodes, for live properties and tracks to reach it; the layout gives each
node id once, and node ids are names apart from item ids.

Since 0.1.0, a `pages` node that is no child of `layers` may give `"size": [width, height]`, in points, each from 100
to 10,000: the size its page is laid out at in the full view ([board_show](#board_show)), which draws that node alone
and scales its page to fit the window, letterboxed, so that a deck looks the same on any screen. The normal view, and
a [snapshot](#snapshot), lay the page out as before. A layout with several such nodes has the first, in the layout's
order, depth first, drawn in the full view. In `layers`, a `size` places the `pages` node as it places any other:

```json
{"column": [{"item": "count"}, {"pages": [{"item": "title"}, {"item": "agenda"}], "page": "slide", "id": "deck", "size": [1280, 720]}]}
```

A row, column, pages or layers with no nodes, a weight that is not a positive number, weights in one row or column
that add up past what a number can hold, `at` on a node that is not in `layers`, `size` on one that is neither in
`layers` nor a `pages` node, a `size` that is not positive or a place past its bounds, a page's `size` outside 100 to
10,000 points, an item named twice or not on the board, a node id given twice, and a layout more
than 32 nodes deep are refused with `bad_layout`; a layout of more than 4,096 nodes with `too_large`. Every node
counts, its items among them. A `pages` node whose `page` the state does not declare is refused with
`no_such_state`, and one whose `page` is not a number with `bad_document`. A problem in a node says where the node
is, as `layout.column[1].pages[0]`, or `.scroll` for the node of a scrolling region.
Removing an item takes it out of the layout too, with any row, column, pages, layers or scrolling region it leaves
empty; a layout left with nothing is the default again.

## State

A board holds named values, its state, each a number, `true` or `false`, or a string, written as a plain JSON
value. The board's document declares each name with its starting value in its `state`, such as
`{"bpm": 90, "key": "A minor", "loop": false}`, and the name keeps the type of that value. The agent reads the
values with [state_get](#state_get) and sets them with [state_set](#state_set); the person changes them as well,
through the board's controls ([Items](#items)), and never the document. A name is an id, a board declares at most
1,000, and a text value holds at most 65,536 bytes of UTF-8; the texts of a board's starting values hold at most
1,048,576 bytes together, and so do the texts of its values, past which a document, a patch or a `state_set` is
refused, and so is an apply or a patch whose values would pass it. A number is never NaN nor infinite: a whole
number within 2^53 reads back as it was written, and any other number as the nearest 64-bit float. `null` is no
value.

Values are not revisions. A value set makes no revision and leaves the board's tab unmarked; the canvas keeps the values
on disk beside the board's revisions before it answers the call that changed them, and they come back when the canvas
starts again. A change the person makes is no revision either and marks no tab; while the person keeps changing a
board's values, the canvas writes them at most four times a second, the last change always, and once more when it ends.
Values that change with a revision are written beside their place first, then the revision, and the values are moved
into place last: a disk that cannot write either fails the call, which changes nothing. Should only that last move fail,
the board keeps its revision, and the canvas writes its values again a second later and when it ends. The names and
their starting values are part of the document: a change to them is a revision, as any other change to the document is.
[board_apply](#board_apply) gives the whole `state`, and a patch's `state` change declares names, or with `null`
declares a name no more ([board_patch](#board_patch)). Whatever declares the names, the values follow one rule: a name
keeps its value while the document declares it with a starting value of the value's type, and starts from its starting
value when it is new, when its type changes, or when a `board_apply` asks for `reset_state`; a name the document
declares no more goes, with its value. In a patch, a name that one change declares no more, or declares with a starting
value of another type, starts from its starting value even when a later change declares it again as it was. So the same
document applied again leaves every value as it is. `board_new`, `item_put`, `item_remove` and `layout_set` leave the
values alone, and a board removed takes its values with it.

## Actions

A board can do things by itself, in the frame the person acts, without its agent. An item's `do`, each of a styled
text's `links`, each key of the document's `keys`, and each `when` of the document hold a list of actions, at most 32,
run in their order, each on the values as the actions before it left them; so do a clock's cues ([Clocks](#clocks)).
An action is an object with exactly one of `set`, `toggle`, `step`, `send` and, since 0.1.0, `clock` and `sound`:

| Action | Does |
| --- | --- |
| `{"set": {"<name>": <value>, ...}}` | Sets 1 to 32 values of the board's [state](#state), each to a number, `true` or `false`, or a string, of the name's type, or to what an [expression](#live-properties) in the value's place gives, which must be of that type. Every expression of one `set` reads the values as the actions before it left them, before the `set` changes any; one that gives no value, as a `format` past a text value's cap, leaves its name as it is. |
| `{"toggle": "<name>"}` | Flips a `true` or `false` value. |
| `{"step": "<name>", "by": 1, "min": 0, "max": 3, "wrap": true}` | Adds `by`, a finite number other than 0 and 1 when not given, to a number. The number stops at `min` and `max`, each optional; with `"wrap": true`, which needs both, a number outside them, as an agent may set one, is brought within them first, and then a step past `max` goes to `min`, and one below `min` to `max`. Turning a page is a step of the number its `pages` node shows ([Layouts](#layouts)). |
| `{"send": "<what>", "values": ["<name>", ...]}` | Records an event of the kind `send` for the board's agent ([Events](#events)), with `what` as the action gives it, each value `values` names, at most 32 and each once, as it stands after the actions before it, and what ran it. |
| `{"clock": "<name>", "transport": "play", "seek": 0}` | Since 0.1.0: moves a clock the board's document declares ([Clocks](#clocks)). `seek`, optional: the position it goes to first, in beats, a number within 1,000,000 either side of 0, or an [expression](#live-properties) that gives one; one that gives no value, or one out of range, seeks nothing. `transport`, optional: `play`, `pause`, or `toggle`, which plays a clock that stands and pauses one that runs. It has one of them or both. A seek passes no cue. |
| `{"sound": "<item>", "transport": "play"}` | Since 0.1.0: plays a sound item of the board ([Sound](#sound)). `transport`: `play`, which plays it from its start, again from its start while it plays; `stop`; or `toggle`, which plays a quiet sound and stops one that plays. Before the person allowed sound on the board, a play from anything but their own direct press, a `when`'s included, makes no sound, and the board asks them. |

What runs them:

| Trigger | When its actions run |
| --- | --- |
| A button's `do` | As the person presses the button, in place of its `press` event. A button with a `do` may leave out `value`; one with both counts its presses in `value` as well. |
| A field's `do` | As the person presses Enter in a field of one line, or Ctrl+Enter in a field of several, where Enter starts a new line. |
| The `do` of a text, a Markdown, an image, a table, a styled text, a code view, a drawing or a 3D view | As the person clicks the item; a 3D view whose `orbit` is not `false`, as the person clicks its view, and once for a double-click ([3D views](#3d-views)). A `send` that a click on the image of an image item ran carries the pixel it fell on, `point` ([Events](#events)); one that a click on a drawing ran, the spot it fell on in the drawing's units, `point`, and the shape it fell on, `shape` ([Drawings](#drawings)); and since 0.1.0, one that a click on a 3D view ran, the point of the scene it hit, `point`, with `node`, `at`, `normal` and `mesh` ([3D views](#3d-views)). |
| A styled text's link | `{"links": {"<name>": [<action>, ...]}}`: as the person clicks a span whose `link` names it, in place of the item's `do`. A `send` it runs carries the span's words as `label` and the link's name as `link` ([Styled text and code](#styled-text-and-code)). |
| A key of `keys` | `{"<key>": [<action>, ...], ...}`: as the person presses the key while the board is in front and no widget has the keyboard, so that one press does not do two things: a field has it while the person types into it, a number's box while the person types a number, and a button or a slider the person reached with Tab, which takes Space, Enter or the arrows itself, until Escape or a click elsewhere. A click on a button gives it no keyboard. A key is named as egui names it, such as `ArrowRight`, `Enter`, `Space`, `A`, `Num1` or `F2`, with `Ctrl+`, `Shift+` or `Ctrl+Shift+` before it, in that order; [describe](#describe) lists the names in `key_names`. A key held down runs its actions once; an expression's `held` says for how long it is down ([Held keys](#held-keys)). |
| A `when` | `{"changes": "<name>", "do": [<action>, ...]}`: as the value `changes` names changes, whoever changed it: the person, the stand-in, an agent's [state_set](#state_set), or an action. The `when`s of the values that changed run after the frame's other actions, each once, in the document's order; a value that changed and changed back sets off none. A change the actions of a `when` make sets off no `when`, so that no loop can form. |
| A clock's cue | `{"at": 4, "do": [<action>, ...]}` or `{"every": 1, "from": 0, "do": [<action>, ...]}` in a clock's `cues`, since 0.1.0: as the running clock passes the cue's position ([Clocks](#clocks)). |

A digit or a punctuation key, every key named neither a letter nor a key that makes no character (an arrow, `Enter`,
`Space`, `Escape`, `Tab`, `Backspace`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Insert`, `F1` to `F35` and
the like), is the character it makes, and Shift is part of it: one layout makes "?" with Shift and another without,
and egui names the character made. So such a key runs its actions with Shift held or not, `Questionmark` however the
layout makes "?", and a binding with `Shift+` before one is `bad_document`, with a hint to bind the character itself:
`Shift+Num1` would never run where Shift with 1 makes "!", which comes as `Exclamationmark`. A letter and a key that
makes no character keep Shift: `Shift+N` and `N` are two keys. A board cannot bind the keys egui takes for itself:
`Tab`, with or without Ctrl or Shift, which moves the keyboard from one widget to the next, and `Ctrl+Plus`,
`Ctrl+Equals`, `Ctrl+Minus` and `Ctrl+Num0`, which zoom the page, and do nothing while the full view fits a page
([board_show](#board_show)); a binding on one is `bad_document`. Since 0.1.0, nor can it bind the canvas's own keys,
`F5` and `F6`, with or without Ctrl or Shift: F5 turns the full view on and off ([board_show](#board_show)), and F6
opens and closes the panel of notes. A binding on one is `bad_document`, and `key_names` leaves them out; a board kept
from a canvas before them that binds one loads as it is, and the binding never runs. Since 0.1.0 (canvas #81)
`Ctrl+V` is the canvas's as well, with or without Shift: with it the person hands the agent what the clipboard holds
([Content from the person](#content-from-the-person)). A binding on it is `bad_document`, one kept from before never
runs, and `V` alone is a board's to bind. Since 0.1.0 (canvas #101) so are `Ctrl+C` and `Ctrl+X`, with or without
Shift: with them the person copies the words they marked, and cuts them out of a field
([Copying out](#copying-out)). A binding on one is `bad_document`, one kept from before never runs, and `C` and `X`
alone are a board's to bind. While the full view is on, Escape is the canvas's too, and leaves it: a board's `Escape`
runs in the normal view.

One trigger, a press, a click, a key, a field's send, a stand-in's step, an agent's [state_set](#state_set) or a
clock's cue, with
the `when`s it sets off, runs at most 256 actions, and records at most 8 `send` events, whose values come to at most
1 MiB of JSON together ([limits](#content-and-limits)), so that no board floods its session's events. Past any of
them, the rest of that trigger's actions do not run: those before keep what they did, a `send` that would pass a cap
is not recorded, and the canvas's log says which board and which trigger met which cap. The triggers of one frame's
input, which are rarely more than one, share the caps.

A toggle, a choice, a slider and a number take no `do`: a `when` on the value each changes does what one would, and a
`do` on one is refused, `bad_content`, as is a button with neither `value` nor `do`. Every event an action records
says by whom in `by`: the person, the stand-in, `agent` for the actions of a `when` that an agent's `state_set` set
off, or, since 0.1.0, `clock` for a cue's actions and those of the `when`s they set off.

Each name an action uses must be one the board's state declares, `no_such_state` otherwise, of the type the action
needs, `bad_document` otherwise: a `set`'s value, or what its expression gives, of its name's type, a `toggle`'s a
`true` or `false`, a `step`'s a number; a `send`'s values and a `when`'s `changes` may be of any type. The names a
`set`'s expression reads count as used too. A `sound` action, and a `sounding`, names a sound item of the board,
`bad_document` otherwise, in a document at its place, such as `items[2].do[0].sound`. A document is checked as a whole,
as for a control's value ([Items](#items)), each problem at its place, such as `items[2].do[0].step`,
`keys.ArrowRight[0].set.mode` or `when[1].changes`. A key egui does not name, one bound twice, a key or a `when` that
runs no action, and an action that does not keep its own rules, such as a `wrap` without both ends, are `bad_document`,
at their places as well. An `item_put` or a patch's put meets the board's state as it stands, and no change declares a
name an action or a `when` uses no more, or gives it a starting value of another type ([board_patch](#board_patch)).
`keys` and `when` come with a [board_apply](#board_apply), and a patch keeps them.

A deck of two pages that a button, the arrow keys and a `when` turn, and a field that sends its text to the agent as
the person presses Enter:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "deck", "title": "The deck", "items": [{"id": "one", "content": {"kind": "markdown", "markdown": "# One"}}, {"id": "two", "content": {"kind": "markdown", "markdown": "# Two"}}, {"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "slide", "min": 0, "max": 1, "wrap": true}]}, {"id": "ask", "content": {"kind": "field", "label": "Ask", "value": "question"}, "do": [{"send": "asked", "values": ["question"]}, {"set": {"question": ""}}]}], "layout": {"column": [{"pages": [{"item": "one"}, {"item": "two"}], "page": "slide"}, {"item": "next"}, {"item": "ask"}]}, "state": {"slide": 0, "question": "", "seen": false}, "keys": {"ArrowRight": [{"step": "slide", "max": 1}], "ArrowLeft": [{"step": "slide", "by": -1, "min": 0}]}, "when": [{"changes": "slide", "do": [{"set": {"seen": true}}]}]}}
{"ok": true, "result": {"board": "deck", "revision": 1, "created": true, "changed": true}}
```

## Live properties

An item's `live`, beside its `content`, gives properties that the board works out from its
[state](#state) each time it draws the item, rather than once as the document gives them. Each is an expression, a
small tree of JSON: a literal, a number, `true` or `false`, or a string, written as it is; or an object with one key,
an operator, whose value is what it works on:

| Expression | Gives |
| --- | --- |
| `{"value": "<name>"}` | The value `<name>` of the board's state holds, of its type. |
| `{"clock": "<name>"}` | Since 0.1.0: the position of a clock the board's document declares, in beats, a number, as it stands as the expression is worked out ([Clocks](#clocks)); not in a clock's `tempo`. |
| `{"playing": "<name>"}` | Since 0.1.0: `true` while the clock runs, and `false` while it stands; not in a clock's `tempo`. |
| `{"sounding": "<item>"}` | Since 0.1.0: `true` while the sound item plays, and `false` while it does not ([Sound](#sound)); not in a clock's `tempo`. |
| `{"eq": [a, b]}`, `{"ne": [a, b]}` | `true` while two expressions of one type are equal, or differ. |
| `{"lt": [a, b]}`, `{"le": [a, b]}`, `{"gt": [a, b]}`, `{"ge": [a, b]}` | `true` while the first number is below, at most, above or at least the second. |
| `{"and": [a, b, ...]}`, `{"or": [a, b, ...]}` | `true` while every one, or one, of two or more `true` or `false` is. |
| `{"not": a}` | The other of a `true` or `false`; it takes one expression, not a list. |
| `{"add": [a, b, ...]}`, `{"mul": [a, b, ...]}` | The sum, or the product, of two or more numbers, taken in their order; a result past the largest number a number holds is that number, of its sign. |
| `{"sub": [a, b]}`, `{"div": [a, b]}`, `{"mod": [a, b]}` | The first number less the second, divided by it, or the remainder of the division, from 0 up to the second's size; a division by 0 gives 0, and so does its remainder; a difference or a quotient past the largest number a number holds is that number, of its sign. |
| `{"choose": [c, a, b]}` | `a` while `c`, a `true` or `false`, is `true`, and `b` while it is `false`; `a` and `b` of one type. |
| `{"format": ["<template>", a, ...]}` | The template, a string, with each `{}` in it replaced by the next value after it: a whole number without a decimal point, a number with one as it is, `true` or `false`, and a string as it is. `{{` and `}}` write one brace. The template has as many `{}` as values follow it. |
| `{"abs": a}`, `{"floor": a}`, `{"round": a}`, `{"sqrt": a}` | Since 0.1.0 (canvas #85), each of one number, not in a list: it without its sign; the whole number at or below it; the whole number nearest it, a half going away from 0; and its square root, 0 for a number below 0. |
| `{"sin": a}`, `{"cos": a}` | Since 0.1.0 (canvas #85): the sine, or the cosine, of one number, not in a list, an angle in degrees; exactly 0, 1 or -1 at a multiple of 90. |
| `{"atan2": [y, x]}` | Since 0.1.0 (canvas #85): the angle of the point in degrees, from -180 to 180, counted from the x axis toward the y axis; 0 for `[0, 0]`. |
| `{"min": [a, b, ...]}`, `{"max": [a, b, ...]}` | Since 0.1.0 (canvas #85): the least, or the greatest, of two or more numbers. |
| `{"clamp": [a, from, to]}` | Since 0.1.0 (canvas #85): the first number held from the second up to the third, `from` where it is below and `to` where it is above; `to` where `from` is above `to`. |
| `{"lookup": [i, a, b, ...]}` | Since 0.1.0 (canvas #85): the one at place `i` among one or more expressions of one type, counted from 0, `a` at 0: the whole part of the number `i`, held to the first and the last, so that a place below 0 gives the first and one past the end the last. Only the one it gives is worked out. |
| `{"len": a}` | Since 0.1.0 (canvas #85): how many characters a string holds; it takes one expression, not a list. |
| `{"random": [a, ...]}` | Since 0.1.0 (canvas #85): a number from 0 up to 1, never 1, that follows from one or more numbers alone: the same for the same numbers in the same order, on any canvas, and unrelated for any others, spread evenly. An expression stays what the board's state makes it so: for another number give it one that changes, a count a `step` adds to or a clock's position. |
| `{"held": "<key>"}` | Since 0.1.0 (canvas #97): `true` while the person holds the key down, and `false` while not ([Held keys](#held-keys)); not in a clock's `tempo`. |

The properties, each of the type its expression must give:

| Property | Of | Type | Does |
| --- | --- | --- | --- |
| `shown` | every item, and a layout's node | `true` or `false` | While `false`, or while it gives no value, the item or the node is not drawn and takes no room, nor are the items in the node. |
| `title`, `caption` | every item | string | Drawn in place of the item's `title` or `caption`: at most its first 4,096 bytes, cut where a character ends, as an item's own words keep to them; an empty string draws none. A `send` by an item that is no control carries its title so. |
| `mark` | every item | `true` or `false` | While `true`, the item is framed, as its `mark` frames it, in place of its `mark` ([Items](#items)); while `false`, or while it gives no value, it is not. A board can so frame the item the person picked itself, as a value of its state says which one it is. |
| `enabled` | a control | `true` or `false` | While `false`, or while it gives no value, the control is drawn greyed and takes no input. |
| `label` | a control | string | The control's words, in place of its `label`, cut as a live `title` is; a press's event carries them, and a `send` by the control. |
| `text` | a text | string | Drawn in place of the text the content holds, as it would be. |
| `markdown` | a Markdown | string | Rendered in place of the source the content holds. |
| `clip_left`, `clip_top`, `clip_right`, `clip_bottom` | every item | number | Since 0.1.0 (canvas #24). The edges the item is drawn within, each a fraction of its box, the box a `mark` frames round its title, its content or control and its caption: `clip_left` and `clip_right` from its left, `clip_top` and `clip_bottom` from its top. All it draws, its title and caption with it, is cut at them, and nothing of it outside them takes the pointer, so that a click there reaches what lies under it. A value below 0 counts as 0 and one above 1 as 1, and while one gives no value its edge is the box's own: 0 for `clip_left` and `clip_top`, 1 for `clip_right` and `clip_bottom`. An edge at the box's own cuts nothing on its side, so that a marked item's frame, drawn round its box, still shows there. A left edge at or past the right one, or a top at or past the bottom, draws nothing of the item, which still takes its room. |

A layout's node gives `shown` alone, and needs no `id` for it. A row shares its width among the nodes it draws, as
though a node not drawn were not in it.

An image over another in [layers](#layouts), its `clip_left` following a value, is a wipe from the one to the other:
the image under it shows left of the line, and the image over it right of it. `canvas compare` writes such a board,
with a slider for the value `wipe`; the put below gives the image over its edge. For two 3D views, their cameras name
the same values, and they turn together ([3D views](#3d-views)).

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "compare", "item": {"id": "after", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}, "live": {"clip_left": {"value": "wipe"}}}}}
{"ok": true, "result": {"board": "compare", "item": "after", "revision": 2, "replaced": true}}
```

A toggle that shows a note, a label that follows a number, and a button that takes a press only while a field holds
text:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "live", "title": "Live", "items": [{"id": "more", "content": {"kind": "toggle", "label": "More", "value": "more"}}, {"id": "note", "content": {"kind": "text", "text": "the note"}, "live": {"shown": {"value": "more"}}}, {"id": "add", "content": {"kind": "button", "label": "Add", "value": "count"}, "live": {"label": {"format": ["Add ({} so far)", {"value": "count"}]}}}, {"id": "name", "content": {"kind": "field", "label": "Name", "value": "name"}}, {"id": "send", "content": {"kind": "button", "label": "Send"}, "do": [{"send": "named", "values": ["name"]}], "live": {"enabled": {"ne": [{"value": "name"}, ""]}}}], "layout": {"column": [{"item": "more"}, {"item": "note"}, {"row": [{"item": "add"}], "live": {"shown": {"lt": [{"value": "count"}, 10]}}}, {"item": "name"}, {"item": "send"}]}, "state": {"more": false, "count": 0, "name": ""}}}
{"ok": true, "result": {"board": "live", "revision": 1, "created": true, "changed": true}}
```

The board works the expressions out as it draws, with the values as they stand in that frame, and as each action
runs: drawing them adds no frame, so a board that nothing changes draws nothing. Each step of the arithmetic that
goes past the largest number a number holds gives that number, of its sign, so that a sum of large numbers still
compares. One that gives no value, as a `format` past a text value's cap of 65,536 bytes, leaves a title, a caption,
a label, a text or a Markdown as the item gives it, and a clip edge at the box's own edge, and counts as `false` for
`shown`, `enabled` and `mark`: the item or the node is not drawn, the control is drawn greyed, and the item is not
framed.

Each expression is checked where its document or its patch is, against the board's state as the change meets it, as
an action's names are ([Actions](#actions)): a property its item's kind lacks is `bad_content`; a name the state does
not declare `no_such_state`; an operator given the wrong types, an expression of another type than its property
needs, or a template whose `{}` do not match its values, `bad_document`; and an expression of more than 256 nodes, or
more than 16 deep, `too_large`. An operator the protocol lacks, a list of the wrong length, and an object of more
than one key do not read: the call that carries one is `bad_request`, as any call that does not read, with no place;
`canvas board apply` and `canvas board patch`, which read each item, change, layout, key and `when` on its own,
report it as `bad_document`, at its place. Each problem is at its place, such as `items[2].live.label`, after the
other problems of the document; a node's is at `layout`, and says where the node is, as `layout.column[2]`. A
board's expressions hold at most 4,096 nodes together, those of its items' and its layout's live properties and
those its actions' `set`s set values to ([limits](#content-and-limits)): past it, the document is `too_large`, last,
at the expression that takes them past it, counted in the document's order, its items' (each its `do`, then its
`live`), its layout's, its keys' and its `when`s'. A patch is checked so as the board will be once it is made, at the
change that brings the expression that takes them past it, the expressions it leaves as they were counted first; an
`item_put` and a `layout_set` are checked alike. No change declares a name an expression reads no more, or gives it
a starting value of another type ([board_patch](#board_patch)).

A [stand_in](#stand_in)'s step at an item not drawn fails as not drawn, and says that its `shown` gives `false`, or
no value: the first step before any step runs, and a later one as it runs, so that a step before it can show it; a
step at a control not enabled fails before it moves the pointer, and says so. A [snapshot](#snapshot)
draws the live properties as the window does, but for `held`, which is `false` in a picture. [describe](#describe)
lists the operators in `operators`, and each kind's live properties in its `live`.

### Held keys

Since 0.1.0 (canvas #97). `{"held": "<key>"}` says whether the person holds a key down as the expression is worked
out, so that a board follows a key for as long as it is down: a clock's cue that moves a value on each of its ticks
while an arrow is held ([Clocks](#clocks)), a caption that shows while Space is. The key is named as a key of `keys`
is ([Actions](#actions)), and alone: with `Ctrl+` or `Shift+` before it, it is `bad_document`, as are a name egui
gives no key, `Tab`, which egui takes for itself, the canvas's own `F5` and `F6`, and a modifier key, such as
`ShiftLeft`, which reaches the canvas as no key of its own. [describe](#describe) lists the names in `key_names`. A
key may be bound in `keys` and asked about as well: its press runs its actions once, and `held` is `true` until it is
let go.

A key counts as held where a key of `keys` would run: on the board in front of the window, while no widget has the
keyboard and no menu is open, and Escape not in the full view, where it is the canvas's. It counts with Shift down or
not; a digit or a punctuation key is the character it makes ([Actions](#actions)), so that the key of 1 pressed with
Shift down is `Exclamationmark` where the layout makes "!" of it. A key keeps the name it went down with until it is
let go, whatever Shift does meanwhile; as it repeats with Shift down, the name of the character it then makes counts
as well. No key counts while Ctrl or Alt is down, which make the canvas's and the desktop's own keys of it, and every
key is let go as the window loses the keyboard. A key that is down as its board comes to the front counts from then
on. Everywhere else `held` is `false`: for a board behind another, in a [snapshot](#snapshot) and in an export.

A live property reads the keys as its frame began. An action reads them as the last frame of its board found them,
whatever set it off. A clock's cue runs as a frame begins, before the page is drawn, and for it the keys that went
down or were let go since then count as well: on a page that took held keys as it was last drawn, a key that goes
down counts for the cues of the next frame, and one let go no longer does, so that a clock moves with a key in the
frame the key reaches the canvas. Where a page only begins to take them, as its board comes to the front or a field
gives the keyboard back, a key counts a frame later. Nothing of a held
key is kept: it is no value of the board's state, nothing of it is on disk, and it records no event, so that a canvas
that starts holds none. A key going down and a key let go each draw a frame. A key held down draws one only as the
desktop repeats it, often about 25 times a second, and only the key pressed last repeats: a board that moves while a
key is held runs a clock, which draws every frame ([Clocks](#clocks)).

On a canvas started for tests, a [stand_in](#stand_in)'s `key` step with `"hold": true` presses a key and keeps it
down on the stand-in's page of the board, and one with `"hold": false` lets it go.

A board whose clock moves `x` four times a second while the right arrow is held, started with Enter:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "walk", "title": "Walk", "items": [{"id": "where", "content": {"kind": "text", "text": ""}, "live": {"text": {"format": ["x is {}", {"value": "x"}]}}}], "state": {"x": 0}, "clocks": {"tick": {"tempo": 240, "cues": [{"every": 1, "do": [{"set": {"x": {"add": [{"value": "x"}, {"choose": [{"held": "ArrowRight"}, 1, 0]}]}}}]}]}}, "keys": {"Enter": [{"clock": "tick", "transport": "play"}]}}}
{"ok": true, "result": {"board": "walk", "revision": 1, "created": true, "changed": true}}
```

## Clocks

Since 0.1.0. A board keeps time by itself, with no agent attached: a song's beat, a slide show's pace, a timer. Its
document declares its clocks in `clocks`, at most 16, each by a name, an id, as an object of:

| Field | What |
| --- | --- |
| `tempo`, optional | Beats a minute, from 1 to 1,000; 60 when not given, so that a clock without a tempo counts seconds. Or an [expression](#live-properties) of the board's state that gives one, such as `{"value": "bpm"}`: as the value changes, the clock goes on at the new tempo from where it stands. While it gives no value, or one outside 1 to 1,000, the clock is held where it stands, and runs on once it gives one again. A tempo follows the board's state alone: `clock`, `playing`, `sounding` and, since canvas #97, `held` in it are `bad_document`. |
| `loop`, optional | `[from, to]` in beats, at least 1/64 of a beat long: a running clock at `to` or past it goes on from `from`, the overshoot kept, so that no time is lost at the wrap, wherever it was played or sought from; one before `from` runs into the loop. Without a loop a clock runs on. |
| `cues`, optional | At most 256, each `{"at": <beat>, "do": [<action>, ...]}`, or `{"every": <beats>, "from": <beat>, "do": [<action>, ...]}`: the actions `do` runs, 1 to 32 ([Actions](#actions)), as the running clock passes the cue's position, `at` one beat, or each `every` beats from `from`, 0 when not given; `every` is at least 1/64 of a beat. |

Whether a clock runs, and where it stands, is the board's state, never its document, and no revision. A clock new to
a board stands at 0, paused, until something plays it: a `clock` action ([Actions](#actions)), the request
[clock](#clock), which `canvas clock` sends, or the person with a `transport` control ([Items](#items)). The person's
use of a transport is no event, as a slider's move is not; a [stand_in](#stand_in)'s `click`, `at` a point of the
item, presses its button or seeks with its slider. Expressions read a clock with `{"clock": "<name>"}`, its position
in beats, and `{"playing": "<name>"}`, whether it runs ([Live properties](#live-properties)). [state_get](#state_get)
answers where each clock stands in `clocks`, beside the values: `playing`, `position` in beats, and `tempo`, left out
while the clock is held.

A clock keeps to the system's clock, not to frames: each play, pause, seek and change of tempo takes where the clock
stands, and when, as its new start, and its position is worked out from that start, so that a frame that comes late
loses no time. A frame reads and moves every clock at the instant its cues ran, first in the frame, so that what it
answers, draws or computes of a clock, and where a play, a pause, a seek or a change of tempo in it starts the clock
from, agree with them: nothing says where a clock stands past the end of its loop, or starts it from there, before the
cue there has run (canvas #89). A cue runs as the running clock passes its position, from where it stood at the frame
before, its own position counted, up to where it stands, once each pass, and again each time its loop brings it round. A
seek or a play passes nothing: a clock that plays from a cue's position, or that a seek brings to one, runs that cue as
it starts, and no cue between where it stood and where it was sought to; but a cue whose own actions play or seek its
clock does not run again where they leave it, though the clock's other cues there do. The canvas wakes for the next cue
when it is due, or a quarter of a second before it when it plays a sound on a board where sound is allowed, to place its
play on the sound device ([Sound](#sound)), and no sooner than a millisecond after its last frame, whether its window is
in front or not, and runs it at the start of the first frame after. A frame that comes late runs the cues it passed in
their order, at most 32 a clock, so 512 a board, and the canvas's log counts those it passes over; once a cue plays,
pauses or seeks its own clock, the cues of that clock after it in that frame do not run. Each cue's actions are a
trigger of their own, with the `when`s they set off ([Actions](#actions)), and the events they record say `by` `clock`:
a `send` carries `clock`, the clock, and `beat`, the cue's beat, in place of an item, a key or a `when`, and a `send` of
a `when` that a cue set off carries that `when` ([Events](#events)). Neither marks anything unread. While a clock of the
board in front runs, the window draws every frame the screen shows, so that what follows a clock moves smoothly, save
while a picture is taken ([snapshot](#snapshot)); once every one stands, it draws only as anything else changes.

In a window, a frame comes when the window system gives one, so that a cue runs up to a frame after its beat while
the window draws every frame, and later while it is minimized, when it is given fewer frames; the events the cue
records carry its beat all the same, in `beat`, and when it ran, in `time`. A cue's play sounds on its beat all the
same, placed ahead on the sound device ([Sound](#sound)).

A `board_apply` that declares a clock the board has already keeps where it stands and whether it runs, a changed loop
wrapping it from there; a clock new to the board stands at 0, paused; and a clock the document declares no more goes.
`reset_state` leaves the clocks as they are. A [board_patch](#board_patch) keeps the board's clocks, as it keeps its
keys and its `when`s, and [board_get](#board_get) answers them as the document declares them. Where each clock stands
is kept on the canvas's disk beside the board's values as it is played, paused or sought, and as the canvas ends,
never while it only runs; a canvas started again finds each clock where it stood, paused, as a clock never runs by
itself. A file of them that does not read is set aside, and the board's clocks stand at 0.

Each clock is checked with its document, each problem at its place, such as `clocks.song.tempo`, `clocks.song.loop`
or `clocks.song.cues[3].every`: past 16 clocks, or 256 cues, `too_large`; a tempo, a loop or a position out of its
range or of another type, and a tempo's expression as any expression is ([Live properties](#live-properties)),
`bad_document`; and a cue's actions as any actions are, at `clocks.song.cues[3].do[0].set.bar`. A clock that an
action, an expression or a transport names must be one the document declares, `no_such_clock` otherwise, at its
place, such as `items[2].content.clock`, `keys.Space[0].clock` or `items[1].live.text`; a patch's changes and an
`item_put` meet the board's clocks as they are.

A song at 90 beats a minute that loops over four bars of four beats, sends its agent each beat, counts its bars, and
plays and pauses with its transport or the space bar:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "song", "title": "The song", "items": [{"id": "play", "content": {"kind": "transport", "label": "Song", "clock": "song"}}, {"id": "bar", "content": {"kind": "text", "text": "bar"}, "live": {"text": {"format": ["bar {} of 4", {"add": [{"value": "bar"}, 1]}]}}}], "state": {"bar": 0}, "keys": {"Space": [{"clock": "song", "transport": "toggle"}]}, "clocks": {"song": {"tempo": 90, "loop": [0, 16], "cues": [{"every": 1, "do": [{"send": "beat", "values": ["bar"]}]}, {"every": 4, "do": [{"step": "bar", "min": 0, "max": 3, "wrap": true}]}]}}}}
{"ok": true, "result": {"board": "song", "revision": 1, "created": true, "changed": true}}
{"protocol": 1, "session": "s1", "request": {"command": "clock", "board": "song", "clock": "song", "transport": "play"}}
{"ok": true, "result": {"board": "song", "clock": "song", "playing": true, "position": 0, "tempo": 90}}
{"protocol": 1, "session": "s1", "request": {"command": "state_get", "board": "song"}}
{"ok": true, "result": {"board": "song", "state": {"bar": 1}, "clocks": {"song": {"playing": true, "position": 6.25, "tempo": 90}}}}
```

## Tracks and transitions

Since 0.1.0. A board's properties move by themselves: with a clock, as a playhead crosses a progression, or as they
change, as a deck's page slides to the next. A track moves a property with a [clock](#clocks), and a transition eases
a property to its new value over a while of the system's clock.

A document's `tracks`, at most 256, are each an object of:

| Field | What |
| --- | --- |
| `clock` | The clock whose position the track follows, as its loop wraps it, so that a track loops with its clock. The document declares it. |
| `item`, `shape`, `node` | What it moves: `item`, an item's id; with `shape`, the id of a shape in that item's drawing ([Drawings](#drawings)), a group's moving the shapes it holds; or `node`, the id of a layout's node ([Layouts](#layouts)). |
| `property` | The property it moves, one its target takes, as below. |
| `keys` | `[[beat, value], ...]`, 1 to 1,000 a track and 10,000 the board's tracks together, each value of the property's type. Beats are within 1,000,000 either side of 0, in order and never decreasing: two keys at one beat make a jump there. |
| `ease`, optional | How a number, a point or a colour goes from a key to the next: `step`, `linear`, `in`, `out` or `in_out`, the last three cubic; `linear` when not given. A property of true or false or of strings always steps, and another ease on it is `bad_document`. |

A track's value at a position is its first key's before the first key, its last key's at the last key and after it,
and between two keys the way from the one to the next as its ease takes it: `step` holds a key's value until the next
key, `in` starts slowly, `out` ends slowly, and `in_out` does both. A colour goes from key to key in linear light, as
the window blends, each shaded for the theme first, as a named colour is.

What a track moves, each property of one type:

| Target | Properties |
| --- | --- |
| An item, by `item` | Its [live properties](#live-properties), each where its kind has it: `shown`, `mark` and `enabled`, true or false; `title`, `caption` and `label`, strings of at most 4,096 bytes; `text` and `markdown`, strings of at most 65,536 bytes; and since 0.1.0 `clip_left`, `clip_top`, `clip_right` and `clip_bottom`, numbers from 0 to 1, which go from key to key as the ease takes them, so that a deck wipes a picture in. |
| A layout's node, by `node`, its `id` | `shown`, true or false; and a pages node's `page`, a number, the page it then shows in place of its value's, its whole part counted as a value's is. |
| A drawing's shape, by `item` and `shape`, its `id` | `shown`, true or false: a shape is shown unless a track hides it; `opacity`, from 0 to 1; `fill` and `stroke`, colours, a name or `#rrggbb`; `stroke_width`, at least 0. |
| A drawing's group, by `item` and `shape` | What a shape takes, and its `move`, a point `[dx, dy]`; its `turn`, in degrees; and its `scale`, a number or `[sx, sy]`, as the group's own are. |
| A scene's camera, by `item` | Since 0.1.0 (canvas #56), besides the item's live properties: `yaw`, in degrees; `pitch`, from -89 to 89; `distance`, from 0.001; and `target`, a point `[x, y, z]`, each number within 1,000,000 either side of 0. |
| A scene's node, by `item` and `shape`, its `id` | Since 0.1.0: `move`, a point `[x, y, z]`; `turn`, degrees, a number about y or `[x, y, z]`; and `scale`, a number or `[sx, sy, sz]`, each 0.000001 to 1,000,000 in magnitude, as the node's own are, each number going from key to key on its own, so that a turn from 350 to 10 degrees goes back the long way. A point light, or a light that gives `aim`, takes no `turn`. |
| A scene's light, by `item` and `shape` | What a node takes, and its `strength`, at least 0, and its `color`, a colour, its name's light shade whatever the theme, as the light's own is. |

At most one track moves a property, and a property a track moves has no live expression: a second track is
`bad_document` at the track, and a track beside a live expression `bad_document` at its `property`. A later change
that gives such a property a live expression is refused too: a put of the item, by [item_put](#item_put) or a patch,
is `bad_document` at the item's `live.<property>`, or at its change, and a layout, by [layout_set](#layout_set) or a
patch, is `bad_layout`. The track's value takes the place of the document's in all that follows from it: what the
window draws, where a click on a drawing falls and which shape it names, a tip, a press's label, a snapshot, and
where a [stand_in](#stand_in)'s step aims. A track's value follows from its clock's position alone: while a clock of
the board in front runs, the window draws every frame ([Clocks](#clocks)), and a paused clock's tracks stand where it
stands, and move as it is sought.

A drawing a track moves is made ready once for the tracks that move it, never again as they move: the shapes under a
group a track moves are made ready in the group's own units, their curves cut fine enough for the largest scale the
track's keys reach, up to 64 times, and placed by the group's transform in each frame, from the values the tracks give
then. A group scaled past 64 times shows its curves' pieces. A document applied with other tracks for a drawing has
it made ready again, for them, and the window shows it as loading until it is, as it does a drawing whose content
changed. A text that a group's scale shrinks to nothing is not drawn.

A document's `transitions`, at most 256, each name their target as a track does, by `item` or by `node`, with:

| Field | What |
| --- | --- |
| `property` | `page`, of a pages node: the page slides. To a higher page the new one comes in from the right as the old one leaves to the left; to a lower page, the other way. Or `shown`, of an item or a node: it fades in as it is shown, taking its room at once, and fades out as it is hidden, keeping its room until it has faded. |
| `secs` | How long it takes: above 0, and at most 10 seconds. |
| `ease`, optional | As a track's, `in_out` when not given; never `step`. |

A transition starts in the frame its value changes, whatever changed it: the person, an action, a
[state_set](#state_set), a cue or a track. It runs in the time of the system's clock, not a board's: a paused clock
does not stop it. One that starts while another of its property is under way takes over from it: the one before ends
at once, and the new one starts from the value it went to. While one is under way the window draws every frame, until
it ends, and what leaves the page, the old page or what fades out, takes no input. A snapshot draws each transition as
it ends, and a [stand_in](#stand_in)'s step aims at what will be drawn. At most one transition eases a property.

Each track and transition is checked with its document, each problem at its place, such as `tracks[3].keys[2]` or
`transitions[0].secs`, with the code a problem of its kind has: a clock the document does not declare, `no_such_clock`;
an item the document lacks, `no_such_item`; a node id the layout lacks, a shape id the drawing lacks, or a node id the
scene lacks, `bad_document`; a `shape` on an item that is neither a drawing nor a scene, `bad_content`; a field of a
scene that names a value of the board's state, `bad_document` at the track's `property`; a property the target lacks,
`bad_content`, as for a live property; a key of another type, beats out of order, a beat or a number out of range, a
string past its property's cap, an ease a property does not take, and `secs` out of its range, `bad_document`, the
string `too_large`; and past a cap, `too_large`. A later change that takes a track's target away, an `item_remove`, an
`item_put` or a `layout_set`, leaves the track in the document, where it moves nothing until a change brings the target
back. A [board_patch](#board_patch) keeps a board's tracks and transitions, as it keeps its clocks; the document applied
again changes them, and [board_get](#board_get) answers them as the document gives them.

A song at 120 beats a minute whose playhead crosses four bars of four beats on a drawing 640 units wide, with the part
it plays under the drawing, and the words of each part on a deck whose page slides as it turns:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "song", "title": "The song", "items": [{"id": "play", "content": {"kind": "transport", "label": "Song", "clock": "song"}}, {"id": "bars", "content": {"kind": "draw", "view": [0, 0, 640, 100], "shapes": [{"rect": [0, 0, 640, 100], "stroke": "gray"}, {"id": "playhead", "group": [{"line": [0, 0, 0, 100], "stroke": "orange", "stroke_width": 3}]}]}}, {"id": "verse", "content": {"kind": "markdown", "markdown": "The verse's words"}}, {"id": "chorus", "content": {"kind": "markdown", "markdown": "The chorus's words"}}, {"id": "turn", "content": {"kind": "button", "label": "Turn"}, "do": [{"step": "part", "min": 0, "max": 1, "wrap": true}]}], "layout": {"column": [{"item": "play"}, {"item": "bars"}, {"id": "words", "pages": [{"item": "verse"}, {"item": "chorus"}], "page": "part"}, {"item": "turn"}]}, "state": {"part": 0}, "clocks": {"song": {"tempo": 120, "loop": [0, 16]}}, "tracks": [{"clock": "song", "item": "bars", "shape": "playhead", "property": "move", "keys": [[0, [0, 0]], [16, [640, 0]]]}, {"clock": "song", "item": "bars", "property": "caption", "keys": [[0, "verse"], [8, "chorus"]]}], "transitions": [{"node": "words", "property": "page", "secs": 0.4}]}}
{"ok": true, "result": {"board": "song", "revision": 1, "created": true, "changed": true}}
```

## Events

An event is something that happened on a board that its session's agent should hear about. This build sends nine
kinds: `press`, a button pressed, `send`, a `send` action run ([Actions](#actions)), `note`, a note the person wrote
([Notes](#notes)), `rating`, the person's Helpful or Not helpful for a board, `chat`, a line the person sent in a
feed ([Chat](#chat)), and, since 0.1.0, `restored`, `archived` and `removed`, what the person did to a board itself
in the window ([Keeping boards](#keeping-boards)), and `handed`, a content the person handed over on a board
([Content from the person](#content-from-the-person)):

```json
{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}
{"seq": 43, "time": 1765400004.5, "session": "s1", "board": "deck", "by": "person", "kind": "send", "payload": {"what": "asked", "values": {"question": "Why two?"}, "item": "ask", "label": "Ask"}}
{"seq": 44, "time": 1765400009.25, "session": "s1", "board": "review", "by": "person", "kind": "send", "payload": {"what": "picked", "values": {"picked": "after"}, "item": "after", "label": "After", "point": [412, 96]}}
{"seq": 45, "time": 1765400010.5, "session": "s1", "board": "review", "by": "person", "kind": "send", "payload": {"what": "opened", "values": {"seen": true}, "item": "intro", "label": "the plan", "link": "plan"}}
{"seq": 46, "time": 1765400012.0, "session": "s1", "board": "song", "by": "person", "kind": "send", "payload": {"what": "picked", "values": {}, "item": "chord", "label": "C major", "point": [29.215, 85.5], "shape": "a3"}}
{"seq": 46, "time": 1765400012.5, "session": "s1", "board": "review", "by": "person", "kind": "note", "payload": {"note": 1, "item": "after", "point": [240, 160], "text": "Less shine here."}}
{"seq": 46, "time": 1765400015.0, "session": "s1", "board": "plan", "by": "person", "kind": "send", "payload": {"what": "spot", "values": {}, "item": "stand", "point": [0.12, 0.575, 0.0], "node": "ball", "normal": [0.4, 0.917, 0.0], "at": [0.12, 0.275, 0.0]}}
{"seq": 46, "time": 1765400016.5, "session": "s1", "board": "plan", "by": "person", "kind": "note", "payload": {"note": 2, "item": "stand", "at": [0.12, 0.275, 0.0], "node": "ball", "text": "This side."}}
{"seq": 47, "time": 1765400020.75, "session": "s1", "board": "review", "by": "person", "kind": "rating", "payload": {"helpful": true, "revision": 3}}
{"seq": 48, "time": 1765400031.5, "session": "s1", "board": "talk", "by": "person", "kind": "chat", "payload": {"item": "chat", "entry": 2, "text": "Yes, go ahead."}}
{"seq": 49, "time": 1765400040.0, "session": "s1", "board": "song", "by": "clock", "kind": "send", "payload": {"what": "beat", "values": {"bar": 1}, "clock": "song", "beat": 5}}
{"seq": 50, "time": 1765400050.0, "session": "s1", "board": "plan", "by": "person", "kind": "restored", "payload": {"from": 3, "revision": 7}}
{"seq": 51, "time": 1765400060.5, "session": "s1", "board": "old", "by": "person", "kind": "archived", "payload": {}}
{"seq": 52, "time": 1765400071.25, "session": "s1", "board": "draft", "by": "person", "kind": "removed", "payload": {}}
{"seq": 53, "time": 1765400080.5, "session": "s1", "board": "review", "by": "person", "kind": "handed", "payload": {"how": "paste", "what": "image", "item": "after", "size": 48213, "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70"}}
{"seq": 54, "time": 1765400091.0, "session": "s1", "board": "review", "by": "person", "kind": "handed", "payload": {"how": "paste", "what": "file", "name": "notes.pdf", "size": 1204388, "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}
```

| Field | What |
| --- | --- |
| `seq` | The event's number in its session's log: from 1, one more for each event, over the log's whole life, across restarts. |
| `time` | When it happened, in seconds since the Unix epoch, to the millisecond. |
| `session` | The session whose board it happened on. |
| `board` | The board. |
| `by` | What set it off: `person`, the person in the canvas's window; `stand_in`, input in the person's place on a canvas started for tests ([stand_in](#stand_in)); `agent`, the actions of a `when` that an agent's [state_set](#state_set) set off; or, since 0.1.0, `clock`, the actions of a clock's cue, and those of the `when`s they set off ([Clocks](#clocks)). Only an event by `person` is the person's. A note says who wrote it with the same names ([Notes](#notes)). |
| `kind` | What happened: one of the kinds below. |
| `payload` | The kind's fields. |

| Kind | Payload |
| --- | --- |
| `note` | `note`: the note's number on its board, as [note_list](#note_list) gives it. `item`, when the note is on an item rather than on the board. `point`, when it is at a pixel of an image item: `[x, y]` in the stored image's own pixels, as a `send`'s `point`. `at`, since 0.1.0, when it is at a point of a scene item: `[x, y, z]`, in the space of `node`, or in the scene's own without one ([3D views](#3d-views)). `node`, with `at`: the node of the scene whose space it is in. `text`: what the person wrote. |
| `rating` | `helpful`: `true` for Helpful, `false` for Not helpful. `revision`: the board's revision the person rated. |
| `chat` | `item`: the feed. `entry`: the entry's number in the feed. `text`: the line the person sent, not blank. |
| `press` | `item`: the button's item. `label`: the button's label as it was drawn: its live `label`'s when it has one, or as the board's document gives it. |
| `send` | `what`: what the action calls it. `values`: each value the action names, with its value as it stood after the actions before it; `{}` for none. One of `item`, `key`, `when` and, since 0.1.0, `clock`, what ran it: `item`, the item whose `do` or link ran it, with `label`, the words the person saw on it, a button's or a field's label or another item's title, when it shows any, or the words of the span of a link clicked, `point`, when a click on an image, a drawing or, since 0.1.0, a 3D view ran it, where it fell, `shape`, since 0.1.0, when a click on a shape of a drawing with an `id` ran it, that id, since 0.1.0 for a click on a 3D view `node`, the id of the innermost node with an `id` round the surface hit, with `at`, the point in that node's space, `normal`, the surface's normal, and `mesh`, the glTF mesh's name of a model's mesh hit ([3D views](#3d-views)), and `link`, since 0.1.0, when a click on a styled text's link ran it, the link's name; `key`, the key as the document binds it; `when`, the value whose change the `when` follows; `clock`, the clock whose cue ran it, with `beat`, the cue's beat: its `at`, or the position of its `every` that the clock passed. |
| `restored` | Since 0.1.0: `from`, the revision of the board's history the person restored; `revision`, the board's new revision, which holds that revision's document ([Keeping boards](#keeping-boards)). |
| `archived` | Since 0.1.0: none. The person archived the board: it has no tab, and keeps everything. |
| `removed` | Since 0.1.0: none. The person deleted the board, as [board_remove](#board_remove) removes one. |
| `handed` | Since 0.1.0 (canvas #81): a content the person handed over on the board, which the store keeps ([Content from the person](#content-from-the-person)). `how`: `paste`, with Ctrl+V, or `drop`, dropped on the window. `what`: `text`, the clipboard's text as UTF-8; `image`, the clipboard's picture, a PNG file; or `file`, a file of the person's, its bytes as they are. `name`, for a file: its name, without its directory. `item`, for a paste: the item the pointer was over, when it was over one. `size`: its length in bytes. `hash`: the hash [content_get](#content_get) reads it by, and an item names it by. |

A `send` that a click on an image item ran carries `point`, `[x, y]`: the pixel of the stored image the click's press
fell on, wherever near it the button is let go, from its top left, each a whole number from 0 to the image's width or
height less 1, however the canvas draws the image scaled. A click whose press fell beside the image, as on the item's
title or its caption, carries none, nor does a click on an image still loading or one that failed to load, a key, a
`when`, or a click on an item of another kind. So the person's pick, and the spot picked on an image, reach the agent
as the `send` the item's `do` records. A chart's point, in its data values, comes with the chart (canvas #25).

A `send` that a click on a drawing ran carries `point` as well, `[x, y]` in the drawing's own units, the units of its
`view`, each rounded to 0.001; and, since 0.1.0, `shape`: the id of the topmost shape with an `id` under the press, or
of the innermost group with one round a shape that has none, its fill or its stroke counted ([Drawings](#drawings)).
A press on no shape with an id, its own or its group's, carries `point` alone. A click on a drawing not yet made ready
carries neither, as a click on an image still loading carries no `point`.

Since 0.1.0, a `send` that a click on a 3D view ran carries `point` as `[x, y, z]`, the point of the scene the click
hit, in metres, each rounded to 0.001, and with it `normal`, and `node` with `at` and `mesh` when the surface hit has
them ([3D views](#3d-views)). Its `at` is that point in the node's space, three numbers, always: a clock's cue carries
its beat in `beat`. A click on the background, or on a view whose models still load, carries none of them.

The canvas of this build sends `press`, each time a button without a `do` is pressed, as a button is how the person
tells the agent something; the button's count goes up in the board's state as well. It sends `send` each time a `send`
action runs, and `note` each time the person writes a note, once the note is kept, by `person`, or by `stand_in` for
a note a [stand_in](#stand_in) step writes; an agent's own note, and a note removed, are no event. It sends `rating`
each time the person picks Helpful or Not helpful for the board in front ([Notes](#notes)), and for a `rate` step of a
[stand_in](#stand_in), by `stand_in`. It sends `chat` each time the person sends a line in a feed's field, once it is
the feed's entry, by `person`, or by `stand_in` for a `chat` step; an agent's own line, which [say](#say) adds, is no
event, and only the field makes one ([Chat](#chat)). Since 0.1.0 it sends `restored`, `archived` and `removed`, by
`person`, each time the person restores a revision of a board, archives a board or deletes one in the window, once the
change is kept; a pin, a board archived for being left unused, and one brought back are no event
([Keeping boards](#keeping-boards)). It sends `handed` for each content the person hands over on the board in front,
once the store keeps it, by `person`, or by `stand_in` for a `hand` step
([Content from the person](#content-from-the-person)). A question an agent puts with `canvas ask` is a board like any
other, and its answer is the `send` its `do` records, with `what` `answer`, and among its values `asked`, the token of
the ask it answers, which tells it from an answer to an earlier ask of the board. The person may change the answer: each
change is another `send` with the same `asked`. [describe](#describe) lists the kinds a canvas sends, each with its
payload's fields. A toggle, a choice, a slider, a number or a field the person changes is [state](#state), which the
agent reads, and no event, unless a `when` on its value sends one; so is anything an agent sets, and a snapshot's
controls change nothing.

Each session has its own log, on the canvas's disk, private to its owner, and reads only its own events. An event is
written to it in the frame it happens, and comes back when the canvas starts again, so its numbers go on. An agent
reads the log a page at a time with [events](#events), which can wait for the next event, or follows it as it grows
with [watch](#watch), which sends each event down an open connection in the frame it happens. A session
keeps its newest 10,000 events and at most 8 MiB of them: older ones go, and a page's `dropped` counts those after
its `since` that went unread. Only the canvas writes events, from what happens in its window. In the crate the event
types serialize and never deserialize, so no request can carry one: a client cannot make up something the person
did.

## Sent and read

Since 0.1.0. A board shows the person whether what they sent has reached the agent, and whether the agent is
listening, so that a wait is never mistaken for a fault.

An event is read once the canvas has given it to its session's agent, and the canvas gives an event only once its
line was written to the agent's connection: in the page an [events](#events) call answers, once the call's connection
wrote the answer, or as a line a [watch](#watch)'s connection wrote, the events it is handed as it begins included.
Not when a page is made, nor when a line waits for a connection that does not take it, as one whose reader stopped
reading, and never for an event a command line reads past without printing it. The socket's buffer is the limit of
what the canvas can know: "read" means written to the agent's connection, and says no more of whether the agent's
process took it in.

The canvas keeps, for each session, the numbers of the events it gave, as merged ranges such as
`[[1, 40], [43, 50]]`: a page written gives the numbers from its first event to its last, those it carried; an empty
page gives none; a `since` on its own gives none; and a page asked for with `peek` gives none.
`canvas say --wait` and `canvas ask --wait` read their pages as peeks while they look for the answer, and once they
find it, read the answer once more on its own, with `since` its number less 1 and `until` its number: so the events
they read past stay unread, and the answer they print is read. If that last read fails, the answer is printed all the
same, and stays unread. The ranges never shrink, but for the numbers below the oldest event the log keeps. They
are kept on the canvas's disk beside the session's log, private to its owner, written at most once a second while
they change and as the canvas stops, and read back when the session's log is first touched after a start, kept to the
events the log holds. A file of them that does not read, that is no regular file, that holds more than 1 MiB, or more
ranges than the events a log keeps can make, is set aside, and the session starts with none given.

A session listens while a watch of it is open, while an `events` call of it waits, a peek's included, and for 10
seconds after it last looked, so that an agent that reads in a loop does not flicker to "not listening" between two
calls. It looks in each `events` answer its connection wrote, a peek's and the empty page a call gets at the end of
its wait included, in the lines a watch's connection wrote, and as a watch ends. A call or a watch whose client closed
its connection counts no more, from the moment the canvas notices it, which is at once. When it last looked is kept in
memory only. [status](#status) reports, for each session whose log the canvas holds, its watches, its waiting calls,
the newest event given to its agent and when it last looked.

Between "read" and the answer, an agent's turn takes seconds or minutes, in which the board would say nothing. Since
0.1.0 (canvas #79) a session's agent says that it is at work, in a few words and for how long it expects to be, with
[working](#working). It is the agent's own line, and the canvas knows no more than that the agent said so. The line
goes with the session's next change, which the work it named has become: the next [board_new](#board_new),
[board_apply](#board_apply), [board_patch](#board_patch), [board_remove](#board_remove), [board_show](#board_show),
[item_put](#item_put), [item_remove](#item_remove), [layout_set](#layout_set), [state_set](#state_set),
[clock](#clock), [note_add](#note_add), [note_remove](#note_remove) or [say](#say) of the session that the canvas
answers without a failure, whether or not it changed anything; a request that only reads ends none, and neither does
one the canvas refused, as the agent is still at it. It goes too with a `working` that replaces it or takes it back,
and by itself once twice the seconds it expected have passed, so that work that takes a little longer still shows,
and the line of an agent that has gone does not stay. It is kept in memory only, and makes no event and no revision.

In the window, the board in front shows it:

- The line under its title goes on, in the quieter colour, to say whether the session listens; when it does not,
  when it last looked, as HH:MM in the canvas's local time, or that it has not since the canvas started; and how many
  events by the person on the board are unread, when any are, those with no item, such as a key's `send`, among them:
  "talk / plan, revision 3 - talk is not listening, last looked 06:02; 2 of your sends wait". It wraps where the
  window is narrow, and none of its words is cut.
- While the session's agent says that it is at work, the line ends with since when, as HH:MM, for about how long,
  in seconds under a minute and in minutes rounded to the nearest from then on, and on what, in the agent's words:
  "talk / plan, revision 3 - talk is listening; 1 of your sends waits; at work since 06:02, about 5 min: running the
  tests". The agent's words come last, after everything the canvas says itself, so that whatever they are, they read
  as what the agent works on. Every board of the session says it, as the line is the session's.
- Each item whose press, click, Enter or choice made the person's latest event shows a small ring while that event is
  unread; once it is read, a check, which goes after 3 seconds. On an item that is no control but sends, by its `do` or
  its links, and has a title, the mark sits just before the title's first line: such a title starts a little way in on
  every page, mark or not, so that its words never run under the mark and never move as it comes and goes. On a control,
  and on an item without a title, it sits at the top right corner of what is drawn: the control, or the item's picture,
  drawing, view or words, not the rest of its place. Neither moves anything or takes input, and each reads at a contrast
  of 3:1 or more on the patch it is drawn on, in the dark and the light theme. An event by `agent`, from a `when` an
  agent's `state_set` set off, or by `clock`, from a cue, shows nothing. The rings are kept in memory only.
- The person's chat entries say "sent" or "read" in their who-line ([Chat](#chat)), and the person's notes beside who
  wrote them in the panel of notes ([Notes](#notes)).
- A ring, a check and a receipt are shown only for an event the log still keeps. An entry or a note says "sent" or
  "read" only while the log keeps, under the number it keeps, its own event: a `chat` event of its board, feed and
  entry, or a `note` event of its board and note. One whose event the log let go, or whose number a log that started
  anew, as when it was set aside or its directory cleared, gave another event, says neither, and an item shows no mark.

The window draws a frame when the ranges or the listening change, and one as a check goes, a session stops
listening or a line that an agent is at work goes as time passes; none else while idle. A canvas started for tests draws them on the [stand_in](#stand_in)'s
page as the window does. A [snapshot](#snapshot) draws none of them: it shows the board as it is, not how it stands
with its agent at the moment.

## Notes

A note is a remark fixed to a board, to one of its items, to a pixel of an image item, or, since 0.1.0, to a point of
a scene item ([3D views](#3d-views)). The person writes one in
the canvas's window, and the session's agent with [note_add](#note_add); [note_list](#note_list) answers every note of
a board, oldest first, each with these fields:

| Field | What |
| --- | --- |
| `note` | Its number on its board: from 1, one more for each note, never given again while the board lasts, across restarts. |
| `by` | Who wrote it: `person`, in the canvas's window; `stand_in`, in the person's place on a canvas started for tests ([stand_in](#stand_in)); or `agent`, the agent of the board's session, with [note_add](#note_add). |
| `time` | When it was written, in seconds since the Unix epoch, to the millisecond. |
| `item` | The item it is on; left out for a note on the board. |
| `point` | With `item`, an image: the pixel it is at, `[x, y]` in the stored image's own pixels from its top left, as a `send`'s `point` ([Events](#events)); left out for a note on the item as a whole. |
| `at` | Since 0.1.0. With `item`, a scene: the point it is at, `[x, y, z]`, in the space of `node`, or in the scene's own without one, so that it moves with its node when the node is moved; left out otherwise. |
| `node` | Since 0.1.0. With `at`: the id of the node of the scene whose space `at` is in. |
| `to` | The note it answers, whose `item`, `point`, `at` and `node` it takes. Only an agent's note has one. |
| `text` | What it says: 1 to 4,096 bytes, not blank. |

A board's notes are kept beside it on the canvas's disk, in a file of their own in the board's directory, a note of the
person's or the stand-in's with `event` as well, the number of its `note` event ([Sent and read](#sent-and-read)),
which `note_list` does not give; and never in a revision: a note makes no revision, and leaves the board's revision
and its values as they are.
[board_apply](#board_apply) and [board_patch](#board_patch) leave the notes alone, those on an item the new document
drops among them: such a note is still listed, and shows on an item of that id again when one comes back.
[board_remove](#board_remove) takes the notes along. A point past the pixels of the image an item shows now, as when
a smaller image took its place, shows as a note on the item, and so does a note at a point of a scene in a node the
scene no longer has. A board holds at most 200 notes, the person's and the
agents' together ([Content and limits](#content-and-limits)).

The person's words are theirs. A note of the person's, or of the stand-in in the person's place, reaches the agent as
a `note` event ([Events](#events)) once it is kept, and only the person removes it, in the window:
[note_remove](#note_remove) removes only an agent's note. An agent's own note is no event: it marks the board's tab,
as [board_show](#board_show) does, without bringing it to the front. A note removed makes no event, and its number is
not given again.

In the window, a Notes toggle at the right end of the tab bar, with the count of the board in front, opens a panel at
the right that lists the board's notes, each with who wrote it, for a note of the person's "sent" or "read" as its
`note` event was given to the agent or not ([Sent and read](#sent-and-read)), where it is, saying so of an item the
board no longer has, or of a node the scene no longer has, and a button that removes it, above the one line in which the
person writes a note: on the board, or on an item, at a pixel of an image or at a point of a 3D view that the person
picks on the board, a line no request, board or action fills. On the board, a note at a pixel is a numbered pin over the
image as it is scaled, a note at a point of a scene a pin over the view where the point shows ([3D views](#3d-views)),
and an item's other notes are a badge with their count beside the top right of what the item draws, clear of its mark's
frame, or over that corner where the item's place leaves no room beside it or its clip edges would cut it there, left of
where the mark of the latest send of an item without a title goes ([Sent and read](#sent-and-read)), none of which takes
room. In layers, every badge is drawn over all the layers, and two that would cover each other stand side by side, or
one under the other where the layers are too narrow for that. The pointer over a pin or a badge shows its notes, a click
on one opens the panel there, and a [snapshot](#snapshot) draws them as the window does, but not the panel.

Beside the Notes toggle, Helpful and Not helpful rate the board in front: a press records a `rating` event by `person`
with the board's revision ([Events](#events)), and the pair shows that pick until the board's next revision or the
canvas's restart, so that pressing it again records nothing and the other one records the change. No request, board
or action presses the pair or makes a `rating`, and a [snapshot](#snapshot) does not draw it.

## Chat

A conversation on a board: an item of the kind `feed` ([Items](#items)), whose entries the session's agent adds with
[say](#say), and, in a feed with `chat`, the person with the field under them. Each entry has these fields, kept on
the canvas's disk:

| Field | What |
| --- | --- |
| `entry` | Its number in its feed: from 1, one more for each entry, never given again while the board lasts, across restarts. A board removed and made again numbers from 1. |
| `by` | Who wrote it: `agent`, the agent of the board's session, with [say](#say); `person`, in the feed's field; or `stand_in`, with a `chat` step of a [stand_in](#stand_in). |
| `time` | When it was written, in seconds since the Unix epoch, to the millisecond. |
| `spans` | Its words, as a styled text's spans ([Styled text and code](#styled-text-and-code)), without `link`; a line the person sends is one span of its words. |
| `event` | For a line of the person's or the stand-in's, the number of its `chat` event in the log of the board's session ([Sent and read](#sent-and-read)); left out for an agent's line, and for a line kept before the canvas kept it. |

A feed holds at most 1,000 entries, and the oldest goes when another comes. A board holds at most 2 MiB of entries over
all its feeds, each counted as the JSON it is kept in, and past that its oldest go, by when they were written, whichever
feed holds them; a feed left with none keeps its numbering. Its entries are kept beside the board, in a file of their
own in the board's directory, as its notes are ([Notes](#notes)), and never in a revision: an entry makes no revision.
They belong to the feed's id: [board_apply](#board_apply) and [board_patch](#board_patch) leave them alone, so that
applying a board's document again keeps its conversation, and an item of that id shows them again when one comes back;
[board_remove](#board_remove) takes them along. `board_get` gives a feed's count of entries as `entries`.

The canvas draws a feed's entries oldest first, each in a frame of its own under a line in the quieter colour that says
who wrote it and when, in the canvas's local time as HH:MM: "You" for the person's entries, "stand-in" for the
stand-in's, and "agent (s1)", the agent with the name of its session, for the agent's, so that a session named `You` is
not taken for the person. A line of the person's or the stand-in's keeps the number of its `chat` event, and its
who-line says, after when it was written, whether its event was given to the agent: "You, 06:12, sent", then
"You, 06:12, read" ([Sent and read](#sent-and-read)); a line kept before the canvas kept that number says neither.
The frame is a shape the canvas draws and no span can: the person's and the stand-in's sit at the feed's right edge,
filled with a colour of their own, the field's background mixed toward the theme's selection colour, and the agent's
at its left edge, on the field's background with a quiet border. Each frame is at most four
fifths of the feed's width, the line of who and when above it, outside it, on its side, and an entry's words wrap and
are clipped inside its frame. So nothing an agent's spans draw, even a line that reads "You, 05:34", reaches the right
edge, where the person's lines are. The theme's text reads on every frame at a contrast of 4.5 or more, in the dark and
the light theme. Only the entries in sight, or near it, are laid out; the others take the height they were laid out at,
or an estimate, so a long feed costs little to show or to resize. A feed is as tall as its entries, up to the room its
layout gives it, as a scrolling region is ([Layouts](#layouts)), and scrolls past that; while it shows the newest entry
it stays there as entries come in, and once the person scrolls up it stays where they are. A board with a feed and no
layout gives the feed the room its other items leave in the window.

Under the entries of a feed with `chat`, a field of one line and a Send button are the person's. The field's words are
the canvas's own, kept in its memory for each board and feed while it runs: they are no value of the board's state, and
no request, document, control, action or `when` sets, fills, reads or sends them, nor does a stand-in but with its
`chat` step. The field's hint names the session the line goes to, "To s1"; when the hint does not fit, the field shows
the session's whole name above it as well. Enter in the field, or Send, which is enabled while the field holds more than
spaces, makes the line the feed's entry by `person`, records a `chat` event in the log of the board's session only
([Events](#events)), clears the field and keeps its focus, for the next line; an Enter held down sends once, and the
field keeps its focus through the repeats. A line the canvas cannot keep, as when the disk refuses it, goes back into
the field, and a line under the field, in the theme's error colour, says it was not sent and why, until the next send or
edit. A line is sent without the spaces at its two ends, and a line that is blank then is not sent; the field takes
at most 4,096 bytes, and a line end in it is sent as a space. A [snapshot](#snapshot) draws the field empty, with its
hint, and nothing in it runs.

The person's words are theirs, and reach the agent as `chat` events, never as an answer to a request. An agent's own
entry is no event: it marks the board's tab, as an agent's note does, without bringing it to the front, and it wakes
the window to draw it.

## Content from the person

Since 0.1.0 (canvas #81). The person hands the agent content of their own on the board in front: a text, a picture or
files. The canvas keeps each in its store as it comes and records a `handed` event in the log of the board's session,
which names the content by its hash ([Events](#events)); the agent reads it back with [content_get](#content_get).
The board does not change: a content handed over is no item, no value and no revision, until the agent puts it on a
board, by its hash.

- **Ctrl+V** on a board hands over what the clipboard holds: the files copied in a file manager, each as a `file`;
  else its text, as a `text`; else its picture, as an `image`, the PNG file the clipboard gives for it. While a field
  has the keyboard, a text is the field's, typed into it as a paste is, and no event; what is no text is handed over
  even then, and a button or a slider that has the keyboard is no field. The event names the item the pointer was
  over, when it was over one. Ctrl+V is the canvas's own key: no board binds it ([Actions](#actions)), and it does
  nothing while a menu is open or a spot is being picked for a note.
- **A drop** of files on the window hands each over as a `file`, for the board in front, where the window system tells
  the window of a drop: under X11, and not under Wayland in this build. Its event names no item.

Nothing asks the person again: the key or the drop is the act, and what it hands over is the agent's to read from then
on. A line at the window's foot says "Reading what you hand over ..." while it is read, then what was handed over, by
name and size, for 8 seconds, as "Handed to the agent: photo.png, 1.2 MB", or why something was not, for 15. Of several
files it says how many, what they hold together, and the names of the first three, as "Handed to the agent: 5 files,
3.4 MB: a.png, b.pdf, c.txt and 2 more"; a name shows on one line, its first 48 characters, with `?` for a control
character and for one that turns the direction of reading. With no board in front nothing is handed over, and the line
says so. No request hands a content over, and none makes the canvas read the clipboard or a file: only the person's key or
drop does, and on a canvas started for tests a `hand` step of a [stand_in](#stand_in), with a content the store holds
already.

The canvas keeps what it is given and never opens it: a file's bytes as they are, whatever the file is; a text as
UTF-8, bytes that are none replaced; and a picture as the PNG file the clipboard gives, of which the canvas checks
only how it begins. Nothing handed over is decoded, shown or run. An item that names it later checks it as its kind,
as it checks any content ([Items](#items)).

| Limit | Value | Past it |
| --- | --- | --- |
| A text or a picture of the clipboard | 16 MiB | not handed over: the line says to save it to a file and hand that over |
| A file, copied or dropped | 256 MiB | not handed over |
| The files of one paste or one drop | 64, and 1 GiB together | the rest are not handed over |
| Pastes and drops being read at once | 4 | a further one is not read: the line says to wait |
| How long the clipboard's owner has to give what it offers | 20 seconds | not handed over |
| What the store keeps of contents that only events name, and no board | 2 GiB | the oldest go, as the collector runs |
| A text of the clipboard typed into a field | 65,536 bytes | cut there |

A text's 16 MiB are counted as the UTF-8 the store keeps. A folder is not taken, nor what is no regular file, an empty
file, a file that cannot be read, or one that changes as it is read: the line names the first of them and counts the
rest. A text for a field is typed only while that field has the keyboard still: when the keyboard moved on before the
clipboard answered, nothing is typed, and the line says so. A file past 16 MiB is read a part at a time and never held whole in
memory. The reading runs off the window's frames, so that a large file or a slow clipboard holds nothing up, and the
event comes once the store keeps the content; a board removed in between gets none.

The clipboard is read as a Wayland compositor gives it to a client of its data-control protocol (`ext-data-control`
or `wlr-data-control`), which KWin and the wlroots compositors have: it needs no window and no focus, and each read
asks for one type and stops at its cap. Under X11, and under a compositor without the protocol, Ctrl+V hands nothing
over and types nothing, and the line says why. The way out of the canvas is [Copying out](#copying-out).

The store keeps a content handed over while its session's log keeps the event that names it, the newest 10,000 events
of the session and 8 MiB of them ([Events](#events)), and for as long as a board names it
([Keeping boards](#keeping-boards)). Of the contents that only events name, and no board, it keeps at most 2 GiB
together (canvas #96): past that the oldest go as the collector runs, by when each was last put, which handing it
over again renews, and none within an hour of that. The event of a content that went stays in the log, and
[content_get](#content_get) answers `no_such_content` for it. An agent that needs one for longer reads it into a file
of its own, with `canvas content get <hash> --out <path>`, or puts it on a board by its hash.

## Copying out

Since 0.1.0 (canvas #101). The person copies words out of the canvas: they mark them by dragging the pointer over
them, and **Ctrl+C** puts what is marked on the clipboard, as plain text. In a field, **Ctrl+X** cuts it out of the
field as well; on a board's words, which the person does not change, Ctrl+X copies. Both are the canvas's own keys:
no board binds them ([Actions](#actions)).

What can be marked is what the canvas draws as words of their own: a text, the words of a markdown or styled content,
a table's cells, the lines of a feed and a chat, a field's text. Words that are part of a picture cannot: those of a
drawing, a chart, a scene, and a label painted over one. An agent that gives the person something to use elsewhere, a
command, a path, a number, writes it as text.

A line at the window's foot says "Copied 34 characters" for 3 seconds, or why nothing was copied, for 15. With nothing
marked, Ctrl+C does nothing and says nothing. A copy is the person's alone: it records no event, changes no state, and
no request makes the canvas write the clipboard.

The clipboard is written as it is read, through the compositor's data-control protocol, on a connection of its own:
the text is offered under the common names of plain text, and the canvas gives it to whoever pastes until something
else is copied. It is the clipboard's while the canvas runs; a clipboard manager, as KDE's desktop has one, keeps it
past that. Under X11, and under a compositor without the protocol, nothing is copied, and the line says why. The
selection that a middle click pastes is not written.

## Keeping boards

Since 0.1.0 (canvas #32, #33), the person keeps boards in the window, from a tab's menu, the "…" at the end of the
tab's line in the pulldown of its session (canvas #94):

- **Pin** keeps the board from being archived for being left unused; its tab, its line in the pulldown of its session,
  shows a pin. A pin is no event.
- **History** opens a band over the page with a slider over the board's history: the revisions its agent authored that
  the disk keeps, oldest first, and its latest last, a refresh or not; a refresh that a crash left shows among them
  until the collector deletes it. A past revision shows in place of the board, to
  look at: its controls are drawn disabled, its values are the board's own for the names the revision declares and
  the starting values for the others, and no clock moves on it. **Restore** applies that revision's document as the
  board's next revision, as [board_apply](#board_apply) applies one without `reset_state`: the values are kept, the
  revision is history, and the agent hears a `restored` event by `person` ([Events](#events)). The revision restored
  stays in the history, and so does the one it replaced, unless that was a refresh, which goes as any refresh does
  once a revision takes its place. This is the one way the person changes what a board is; everything else the person
  does is state, events and notes.
- **Archive** puts the board away. Its tab goes, its clocks pause, its sounds stop and none plays on it until it is
  brought back, whatever the settings allow; it keeps its revisions, values, notes and feeds, [board_list](#board_list) says `"archived": true`, and the agent
  hears an `archived` event. An agent's change to an archived board is taken and opens no tab. The "Boards" menu at the
  right of the tab bar lists the archived boards, and brings one back with its tab in front, as do
  [board_show](#board_show), and an apply or a patch with `show`; a board brought back is no event.
- **Delete** asks for the person's yes in a band over the page, and then removes the board, as
  [board_remove](#board_remove) does; the agent hears a `removed` event.

The "Boards" menu sets as well how long an unpinned board may be left unused before the canvas archives it: never, as
it is until the person picks a time, a day, a week or a month. The canvas keeps the choice in its settings file, the
one that allows sound ([Sound](#sound)), as `archive_after_days`, a whole number of days from 1 to 3,650; any other
value, or none, is never. A board is in use while it is in front in the window, and when it gets a new revision; the
canvas looks for boards left unused at most once a minute, as its window draws, and a board archived so is no event.
A canvas without a window archives none.

The canvas keeps its disk bounded with a collector, a thread of its own that runs ten minutes after the canvas starts
and then every hour, off every frame:

1. Each board keeps its first revision, its latest, and the newest 100 its agent authored. Older authored revisions
   go, and so do refreshes a later revision took the place of that a crash left. A board with a revision that does not
   read, or with a file of a newer format, is left as it is. A revision cut short that a board went on past, as after
   a power cut, is set aside in the board's directory as the canvas loads, under a name that begins with `.unread-`.
2. Each content of the store that no file under the boards' directory names, that no session's log of events names,
   and that nobody put, asked about with [content_has](#content_has), read or used within the last hour, is deleted.
   Every file counts: revisions, values, notes, feeds, and what the canvas set aside for the person to look into; and
   since 0.1.0 (canvas #81) every file beside the sessions' logs, so that what the person handed over stays while a
   `handed` event names it ([Content from the person](#content-from-the-person)); of what only those files name, the
   newest 2 GiB count as named, and the older contents go (canvas #96). A content a board's file names that is a model keeps
   what it names in turn, the buffers and images beside a glTF and those a GLB's JSON names. So a client has an hour
   from its [content_put](#content_put), or from a [content_has](#content_has) that found the content, to name it on a
   board, and the hour holds when the canvas starts again in between.
3. A file the collector cannot read as it reads them holds the second step up: a board's revision that is not JSON,
   any file of a newer format than the canvas reads, or one it may not read. No content is deleted while one stands,
   and [status](#status) names each, with why, in `store`'s `collected`, until it is moved away or can be read. A
   board that moves as the collector reads, as one removed does, keeps that pass from deleting any content.

[status](#status) says what the last pass did. A board's notes, values and feeds are never collected: they go with
the board.

## Every request

Each example is a call and its answer. The command line's own commands are in its `canvas help`.

### status

The canvas's versions, how long it has run, how many sessions and boards it holds, how many [watch](#watch)
connections are open (`watchers`), and its process id, for a person who has to end a canvas that no longer answers.
It needs no session and is answered whatever the version.

Since 0.1.0, `listening` says how each session whose event log the canvas holds listens
([Sent and read](#sent-and-read)), ordered by session, and is `[]` for a canvas that holds none. A session's log is
held from the first call or input that touches it after the canvas started.

| Field | What |
| --- | --- |
| `session` | The session. |
| `watches` | How many [watch](#watch) connections of it are open, those whose client has gone not counted. |
| `waiting` | How many [events](#events) calls of it wait for its next event, those whose client has gone not counted. |
| `read` | The number of the newest event the canvas gave its agent, its line written to the agent's connection; 0 for none. |
| `newest` | The number of its log's newest event; 0 before the first. |
| `looked` | When it last looked, in seconds since the Unix epoch, to the millisecond; `null` when it has not since the canvas started. |
| `working` | Since 0.1.0 (canvas #79): the session's line that its agent is at work, while it stands, as [working](#working) answers it: `{"words": ..., "since": ..., "secs": ..., "until": ...}`. Left out while the session has none, and by a canvas older than the field. |

A session listens while `watches` or `waiting` is more than 0, and for 10 seconds after `looked`.

Since 0.1.0, `window` says what the canvas's window knows of whether its person is there, for an agent to judge
whether a board will be seen now: the mirror of [Sent and read](#sent-and-read). It is `null` for a canvas that runs without a window, and
from a canvas older than the field. Only the window's own input is read, nothing outside the canvas, and none of it is
kept on disk: a restart starts it afresh.

| Field | What |
| --- | --- |
| `focused` | Whether the window has the keyboard focus, where the person's keys go. The desktop may give it to the window once, when it opens, with nobody there, so while `last_input` is `null` it says nothing of the person. |
| `visible` | Whether the person can see the window, as far as the canvas can tell: `false` while the windowing system says it is fully covered, whatever has the focus or the pointer; else `true` while it has the keyboard focus or the pointer is over it; else `null`. Wayland tells a window neither that it is covered nor that it is minimized, so there a window the person is not in reads `null`. |
| `last_input` | When the person last used the window, in seconds since the Unix epoch, to the millisecond; `null` when they have not since the canvas started. A key or a mouse button pressed, the wheel turned, a touch, a touchpad gesture, text from an input method, and the pointer moved over the window count; a key or a button released, the pointer arriving over a window that came up under it, and the window gaining or losing the focus do not. |
| `front` | The board in front, the one the window shows, as `{"session": ..., "board": ...}`; `null` while there is none. |
| `full` | Since 0.1.0: the board the full view shows ([board_show](#board_show)), as `{"session": ..., "board": ...}`, the board in front; `null` while the window shows its tabs. |

Since 0.1.0, `sound` says how the canvas's sound stands ([Sound](#sound)); a canvas older than the field leaves it out.

| Field | What |
| --- | --- |
| `device` | `closed` while no sound has played since the canvas started, or since the device was closed after a quiet minute; `open` while the device is open, or opening; `failed` when it did not open, which the next play tries again; `silent` for a canvas started for tests, which opens none. |
| `settings` | What the settings file allows: `allowed`, every board, or `board by board`, the boards the person allowed sound on. |
| `chimes` | Since 0.1.0 (canvas #31): the chimes ([Sound](#sound)), as `{"on": [...], "played": ..., "passed_over": ...}`: `on`, the kinds the person turned on, in the order `board`, `show`, `chat`, `[]` until they do; `played`, how many chimes agents' requests set off played since the canvas started; and `passed_over`, how many of kinds turned on were passed over since then. A canvas older than the field leaves it out. |

Since 0.1.0 (canvas #33), `store` says how the canvas's store stands ([Keeping boards](#keeping-boards)); a canvas
older than the field leaves it out.

| Field | What |
| --- | --- |
| `bytes` | How many bytes the store's contents take. |
| `cap` | The most they may take, 16 GiB ([Content and limits](#content-and-limits)). |
| `collected` | What the collector's last pass did, `null` before its first: `at`, when it ended, in seconds since the Unix epoch; `revisions`, how many revisions it deleted; `contents` and `bytes`, how many contents it deleted and how many bytes they took; and `held_up`, left out when empty, each file that held the collecting of contents up, with why. |

Since 0.1.0 (canvas #74), `format` is the format of the files the canvas writes on disk, the newest it reads; a
canvas older than the field leaves it out, which reads as 0. Each file says its format, and so do the data and the
state directories, each in `format.json`; a file without one is of format 1. A canvas never goes on from what a newer
build wrote: a directory of a newer format refuses its start, with the number and the build that wrote it, which
`canvas start` shows from the log; and a board a file of which is of a newer format is held back, left on disk as it
is. `held_back` lists those boards, each as `{"session": ..., "board": ..., "file": ..., "format": ...}`, the file by
its name in the board's directory, such as `7.json`, and is left out when there are none. A held-back board is in no
list, and no board is made anew under its id: such a call is `io`, which names the file and its format.

```json
{"protocol": 1, "request": {"command": "status"}}
{"ok": true, "result": {"app": "0.1.0", "protocol": 1, "uptime_secs": 5400, "sessions": 2, "boards": 3, "watchers": 1, "pid": 31337, "format": 1, "listening": [{"session": "s1", "watches": 1, "waiting": 0, "read": 42, "newest": 43, "looked": 1765400031.5, "working": {"words": "running the tests", "since": 1765400030.25, "secs": 300, "until": 1765400630.25}}, {"session": "s2", "watches": 0, "waiting": 0, "read": 0, "newest": 0, "looked": null}], "window": {"focused": false, "visible": null, "last_input": 1765400020.25, "front": {"session": "s1", "board": "plan"}, "full": null}, "sound": {"device": "closed", "settings": "board by board", "chimes": {"on": ["show", "chat"], "played": 4, "passed_over": 9}}, "store": {"bytes": 2200000, "cap": 17179869184, "collected": {"at": 1765399500.75, "revisions": 12, "contents": 3, "bytes": 40960}}}}
```

### stop

Ends the canvas; its boards stay on disk. It needs no session and is answered whatever the version. The canvas
answers first and ends after that frame; `canvas stop` waits until it has ended before it prints the answer.

```json
{"protocol": 1, "request": {"command": "stop"}}
{"ok": true, "result": null}
```

### describe

What the canvas has: the requests it answers, the fields of an item, each kind with what it shows, its fields and its
limits, the fields of a layout's node, the fields of a `board_apply` (`apply`), the changes of a `board_patch`
(`changes`), the types a value of a board's [state](#state) may have (`values`), the fields every [event](#events) has
(`event`), each kind of event it sends with what it means and its payload's fields (`events`), the keys of a
[stand_in](#stand_in)'s step (`steps`) when it was started for tests, the keys of an [action](#actions) (`actions`),
what runs actions (`triggers`), the names of the keys a board may bind (`key_names`), the operators of an expression
(`operators`), each kind's [live properties](#live-properties) in its `live`, since 0.1.0 the fields of a track
(`tracks`) and of a transition (`transitions`), what each target of one takes (`targets`: what any item takes said once,
under `item`, and each kind's own under `item:<kind>`) and their eases (`eases`)
([Tracks and transitions](#tracks-and-transitions)), and the fields of a [snapshot](#snapshot)'s moment (`moments`),
since 0.1.0 the fields a snapshot carries beside `command` and `board` (`snapshot`), since 0.1.0 the kinds of chime, each with what sets it off (`chimes`, [Sound](#sound)), and its limits by name, in
bytes, pixels, counts and seconds. It needs no session. A request the protocol has that a build does not answer yet is
left out of `requests`, and so is [stand_in](#stand_in) by a canvas with a window, as only a canvas started for tests
answers it; this page shows a canvas that answers them all. A client reads a description of another build leniently: it
passes over keys it does not know, as later builds add to it, and takes a list that is missing as one that says nothing.
Since 0.1.0 the limit `page_points`, the most points of a side of a `pages` node's page in the full view, says that the
canvas has the full view ([board_show](#board_show)): the command line asks before it sends a call that uses it, and a
canvas whose limits lack it is too old for it. The answer, shortened here to one entry of each list but `requests`:

```json
{"protocol": 1, "request": {"command": "describe"}}
{"ok": true, "result": {"build": "0.1.0", "protocol": 1, "requests": ["status", "stop", "describe", "board_new", "board_apply", "board_patch", "board_list", "board_get", "board_remove", "board_show", "item_put", "item_remove", "layout_set", "state_get", "state_set", "clock", "content_put", "content_part", "content_has", "content_get", "snapshot", "events", "watch", "note_add", "note_list", "note_remove", "say", "working", "stand_in"], "item": [{"name": "title", "type": "string", "required": false, "means": "a heading shown above the item, at most 4,096 bytes", "since": "0.1.0"}], "kinds": [{"kind": "text", "shows": "the text as written, in a fixed-width font; a very long text shows its beginning", "since": "0.1.0", "fields": [{"name": "text", "type": "string", "required": true, "means": "the text; or `hash` in its place", "since": "0.1.0"}, {"name": "hash", "type": "hash", "required": false, "means": "in place of `text`: the hash of a UTF-8 text the canvas's store holds, as `content_put` answers it, so that the content travels once", "since": "0.1.0"}], "limits": ["at most 16 MiB of UTF-8", "the whole call that carries it at most 23,418,200 bytes, an `item_put`, or a `board_apply` or `board_patch` with all else it carries, in which JSON writes each line end, tab, quote and backslash of the text in two bytes and each other control character in six"], "live": [{"name": "shown", "type": "expression", "required": false, "means": "true or false: whether the item is drawn; one not drawn takes no room, and the stand-in cannot reach it", "since": "0.1.0"}, {"name": "title", "type": "expression", "required": false, "means": "text: the heading above the item, in place of its `title`", "since": "0.1.0"}, {"name": "caption", "type": "expression", "required": false, "means": "text: the line below the item, in place of its `caption`", "since": "0.1.0"}, {"name": "mark", "type": "expression", "required": false, "means": "true or false: whether the item is framed for the person to see, in place of its `mark`; one that gives no value frames nothing", "since": "0.1.0"}, {"name": "text", "type": "expression", "required": false, "means": "text: what the item shows, in place of its content's text", "since": "0.1.0"}, {"name": "clip_left", "type": "expression", "required": false, "means": "a number: the left edge the item is drawn within, a fraction of its box, the box a mark frames, from its left, 0 when it gives none; outside 0 to 1 it counts as the nearer end, a left edge at or past the right one, or a top at or past the bottom, draws nothing, and nothing outside the edges takes the pointer", "since": "0.1.0"}, {"name": "clip_top", "type": "expression", "required": false, "means": "a number: the top edge it is drawn within, a fraction of its box from its top, 0 when it gives none; as `clip_left`", "since": "0.1.0"}, {"name": "clip_right", "type": "expression", "required": false, "means": "a number: the right edge it is drawn within, a fraction of its box from its left, 1 when it gives none; as `clip_left`", "since": "0.1.0"}, {"name": "clip_bottom", "type": "expression", "required": false, "means": "a number: the bottom edge it is drawn within, a fraction of its box from its top, 1 when it gives none; as `clip_left`", "since": "0.1.0"}]}], "layout": [{"name": "item", "type": "id", "required": false, "means": "an item of the board, placed here; a node has exactly one of `row`, `column`, `item`, `pages`, `scroll` and `layers`", "since": "0.1.0"}], "apply": [{"name": "reset_state", "type": "boolean", "required": false, "means": "whether every value of the board's state starts again from its starting value, rather than keep the value it has", "since": "0.1.0"}], "changes": [{"name": "title", "type": "string", "required": false, "means": "the title on the board's tab", "since": "0.1.0"}], "values": [{"name": "bool", "type": "boolean", "required": false, "means": "true or false", "since": "0.1.0"}], "event": [{"name": "time", "type": "number", "required": true, "means": "when it happened, in seconds since the Unix epoch, to the millisecond", "since": "0.1.0"}], "events": [{"kind": "press", "means": "a button without `do` was pressed; each press is one, and its count goes up in the board's state as well", "since": "0.1.0", "payload": [{"name": "item", "type": "id", "required": true, "means": "the button's item", "since": "0.1.0"}, {"name": "label", "type": "string", "required": true, "means": "the button's label as it was drawn: its live `label`'s when it has one, or as the board's document gives it", "since": "0.1.0"}]}], "steps": [{"name": "by", "type": "number[]", "required": true, "means": "with `scroll`: [dx, dy], how far the region's content moves, in points, each from -100,000 to 100,000: a positive dy brings what is further down into sight; every region scrolls up and down only, so dx moves nothing yet", "since": "0.1.0"}], "actions": [{"name": "set", "type": "object", "required": false, "means": "values of the board's state, 1 to 32, each a name with the value it is set to, a number, true or false, or a string of the name's type, or an expression that gives one, computed from the values as they stand after the actions before it; an action has exactly one of `set`, `toggle`, `step`, `send`, `clock` and `sound`", "since": "0.1.0"}], "triggers": [{"name": "do", "type": "action[]", "required": false, "means": "an item's: run as the person presses a button, presses Enter in a field of one line or Ctrl+Enter in one of several, or clicks a text, a Markdown, an image, a table, a styled text, a code view, a drawing or a 3D view, whose click picks a point of its scene; a button with `do` records no `press`, and may leave out `value`. A click on a span of a styled text that names one of its item's `links` runs that link's actions in its place, and a click on a 3D view's node that gives `do`, or on what the node holds, the `do` of the innermost such node round the surface hit", "since": "0.1.0"}], "key_names": ["ArrowDown"], "operators": [{"name": "value", "type": "id", "required": false, "means": "a value of the board's state, by its name, which the state declares: of its type", "since": "0.1.0"}], "tracks": [{"name": "clock", "type": "id", "required": true, "means": "the clock whose position the track follows, as its loop wraps it, which the document declares", "since": "0.1.0"}], "transitions": [{"name": "item", "type": "id", "required": false, "means": "the item whose `shown` it fades; a transition names `item` or `node`", "since": "0.1.0"}], "targets": [{"name": "item", "type": "object", "required": false, "means": "any item, by `item`, which takes these and those of its kind, `item:<kind>`: `shown`, true or false; `title`, a string of at most 4,096 bytes; `caption`, a string of at most 4,096 bytes; `mark`, true or false; `clip_left`, a number from 0 to 1; `clip_top`, a number from 0 to 1; `clip_right`, a number from 0 to 1; `clip_bottom`, a number from 0 to 1", "since": "0.1.0"}], "eases": [{"name": "step", "type": "string", "required": false, "means": "the key's value holds until the next key; a track's only, and always for true or false and strings", "since": "0.1.0"}], "moments": [{"name": "clocks", "type": "object", "required": false, "means": "positions in beats by the name of a clock the board's document declares, each within 1,000,000 either side of 0, taken as a seek takes one: a loop wraps it, and one below 0 is a count-in; a clock left out stands where it stands now, playing or not", "since": "0.1.0"}], "snapshot": [{"name": "item", "type": "id", "required": false, "means": "the one item to draw, alone across the picture; the whole board when left out", "since": "0.1.0"}], "chimes": [{"name": "board", "type": "string", "required": false, "means": "\"A new board\": an agent's request made a board its session did not have: a `board_new` that answers `created`, or a `board_apply` that makes one; off until the person turns it on in the window's \"Chimes\" menu, and passed over while the person types in the canvas, for the board in front of the window that has the focus, and within two seconds of the last chime", "since": "0.1.0"}], "limits": {"action_names": 32, "actions": 32, "answer_secs": 30, "beats": 1000000, "board_expression_nodes": 4096, "board_items": 1000, "board_marks": 1000, "board_scenes": 16, "board_shadowed_lamps": 8, "board_track_keys": 10000, "board_triangles": 20000000, "chat_line_bytes": 4096, "clocks": 16, "code_lines": 20000, "content_bytes": 16777216, "cues": 256, "cues_a_frame": 32, "draw_points": 100000, "draw_shapes": 10000, "events_kept": 10000, "events_kept_bytes": 8388608, "events_page": 1000, "events_page_bytes": 1048576, "expression_depth": 16, "expression_nodes": 256, "feed_entries": 1000, "feeds_bytes": 2097152, "group_depth": 16, "id_bytes": 64, "image_pixels": 50000000, "image_side": 16384, "keys": 100, "label_bytes": 4096, "layout_depth": 32, "layout_nodes": 4096, "line_bytes": 23418200, "links": 100, "marks": 100, "model_triangles": 2000000, "note_bytes": 4096, "notes": 200, "open_puts": 4, "page_points": 10000, "part_idle_secs": 600, "parted_bytes": 268435456, "patch_changes": 1000, "say_bytes": 16384, "say_spans": 1000, "search_bytes": 1024, "scene_lamps": 64, "scene_models": 64, "scene_nodes": 1000, "scene_shadowed_lamps": 4, "scene_suns": 10, "scene_triangles": 10000000, "shape_points": 4096, "small_line_bytes": 1048576, "snapshot_moments": 16, "sound_secs": 86400, "sounds": 32, "spans": 250000, "state_bytes": 1048576, "state_names": 1000, "state_text_bytes": 65536, "store_bytes": 17179869184, "table_cells": 250000, "table_columns": 1000, "tempo": 1000, "track_keys": 1000, "tracks": 256, "transition_secs": 10, "transitions": 256, "trigger_actions": 256, "trigger_send_bytes": 1048576, "trigger_sends": 8, "wait_secs": 110, "watch_queue": 1000, "watches": 64, "whens": 100, "working_bytes": 160, "working_secs": 3600}}}
```

### board_new

Makes a board. On an id the session already has, it gives that board the new title and answers `created: false`. A
new title is a change, and makes a revision; the title the board has already changes nothing.

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_new", "board": "plan", "title": "The plan"}}
{"ok": true, "result": {"board": "plan", "revision": 1, "created": true}}
```

### board_apply

A whole board in one call: makes the board, or makes the session's board of that id what the call says, its
`title`, its `items` in their order, its `layout`, its `state`, the names of its [state](#state) with their
starting values, its `keys` and `when` ([Actions](#actions)), and since 0.1.0 its `clocks` ([Clocks](#clocks)), and
its `tracks` and `transitions` ([Tracks and transitions](#tracks-and-transitions)), as one revision. An item the board has that the call leaves out is taken off it. Without a `title`
the board takes its id as its title; without a `layout` it shows its items in one column; without a `state` it
declares no names. Each content comes in the call or is named by its hash ([Items](#items)), and the call is read
past the small line cap, as [item_put](#item_put) is; the tables it carries hold 250,000 cells together, and its
layout 1,048,576 bytes of JSON ([Content and limits](#content-and-limits)). The board as it is already makes no
revision: the answer says `changed: false` and the revision as it was. With `"show": true` the board's tab comes to
the front inside the canvas once the call is done, as [board_show](#board_show) brings it, whether the board changed
or not; a call refused shows nothing.

Since 0.1.0 (canvas #73), `"transient": true` makes the revision a refresh rather than history, for a board an agent
keeps live, such as a chart redrawn from a feed: it keeps its number, and the board's next revision, of either kind,
takes its place on disk. So a board refreshed a thousand times holds what was authored, and its latest revision; an
older refresh is `no_such_revision` to [board_get](#board_get). A call without it that leaves a refresh as it is,
such as the same document applied again, keeps that refresh as history. A call that changes nothing makes no
revision either way. [board_patch](#board_patch) and [item_put](#item_put) take it too.

The values of the board's state follow the names the call declares by the rule of [State](#state): a board applied
again keeps them. With `"reset_state": true` every value starts again from its starting value, whether the board
changed or not; values that start again are no revision, and alone they leave the answer at `changed: false`. A
board with its state, and the same board started again:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "compare", "title": "Before and after", "items": [{"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "markdown": "The hair round left **two** choices."}}, {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "alt": "the old hair, side view"}}, {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}], "layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}]}]}}}
{"ok": true, "result": {"board": "compare", "revision": 1, "created": true, "changed": true}}
```

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "song", "title": "The song", "state": {"bpm": 90, "key": "A minor", "loop": false}}}
{"ok": true, "result": {"board": "song", "revision": 1, "created": true, "changed": true}}
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "song", "title": "The song", "state": {"bpm": 90, "key": "A minor", "loop": false}, "reset_state": true}}
{"ok": true, "result": {"board": "song", "revision": 1, "created": false, "changed": false}}
```

The canvas checks the whole call before it changes anything. A call with problems changes nothing, not even the
title, and answers `bad_document` with every problem it found, each in its place, so that one try shows them all
([Failures, by example](#failures-by-example)). A store that is full or a disk that fails ends the call at once,
with that failure. The contents a call carries are written as they are checked and are in the store once the whole
call is: they are made durable together, at the call's end (canvas #83), and those of a call with problems are not
kept.

Since 0.1.0 (canvas #82), the answer to a document that changed the board says, as `cut`, which of its items show
their content in part, each with its id as `item` and what it leaves out, as a [snapshot](#snapshot)'s `look` says
it: a table's `rows`, a text's `chars` and `more_bytes`, a document's `blocks`. It is left out when every item shows
all it has, as on most boards, and by a document that changed nothing. So an agent learns from the change itself that
the person sees 500 of its table's 10,000 rows:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "builds", "items": [{"id": "builds", "content": {"kind": "table", "hash": "7c2f9a1e5b3d4c6f8a0e1d2c3b4a5968"}}]}}
{"ok": true, "result": {"board": "builds", "revision": 2, "created": false, "changed": true, "cut": [{"item": "builds", "rows": [500, 10000]}]}}
```

`canvas board apply <board> --file <document>` reads a document, the request without its `command` and `board`, in
which a content may give `file`, a path read as `canvas item put --file` reads it, in place of its own field, such as
`{"kind": "image", "file": "before.png"}`. It sends only the files the store lacks, as [content_has](#content_has)
says, each with [content_put](#content_put), or past 16 MiB in parts with [content_part](#content_part), and then the
board in one call: the same document again sends no file and makes
no revision. It checks the document as the canvas does, with the crate's `document_problems`, `state_problems`,
`doing_problems`, `action_problems`, `clock_problems`, `clock_use_problems` and, since 0.1.0, `track_problems`, and
answers `bad_document` before
anything goes out, so that the canvas has left to find only what it alone can see: whether an image decodes, and what
a hash names in its store. `--show` asks for `show`, `--reset-state` for `reset_state`, and `--transient` for
`transient`. `--snapshot <path>` sends
a [snapshot](#snapshot) of the board once the board is applied, and adds to the result `snapshot`: what
`canvas snapshot` prints for it, `{"ok": true, "result": {"path": ..., "drawn_at": ...}}`, or
`{"ok": false, "error": {...}}` when there is no picture, which leaves the board applied. A refused document takes no
picture. `canvas help board apply` tells the rest. `canvas show <file>...` writes such a document from files, one
item each, and applies it so, with `show`; it takes `--snapshot` too.

### board_patch

Changes the session's board by a list of small changes in one call, applied in their order, together or not at all,
as one revision. Each change is an object of one key, which names it:

| Change | Does |
| --- | --- |
| `{"put": <item>}` | Puts an item as [item_put](#item_put) does: one of an id the board has replaces that item in its place, and a new one goes at the end. Its content comes in the call or is named by its hash. |
| `{"remove": "<item>"}` | Removes an item as [item_remove](#item_remove) does, from the layout too; one the board does not have is no failure. A sound item that anything of the board names is not removed, nor put as another kind ([Sound](#sound)). |
| `{"set": {"item": "<item>", ...}}` | Gives an item on the board new words: `title`, `caption`, and for an image `alt`, each a string; a new `mark`, `true` or `false`, and for an image new `marks`, a list as an item's ([Items](#items)), which on an item that is no image is `bad_content`; each `null` to take it away. A field left out stays as it is, and the item keeps its content and its place. |
| `{"layout": <node>}` | Sets the layout as [layout_set](#layout_set) does; `null` goes back to the default, one column. |
| `{"title": "..."}` | Sets the title on the board's tab. |
| `{"state": {"<name>": <value>, ...}}` | Declares names of the board's [state](#state), each with its starting value, or with `null` declares a name no more; one the board does not declare, declared no more, is no failure. Each value follows the rule of [State](#state), and the board declares at most 1,000 names after the change, their starting values' texts at most 1,048,576 bytes together. A name a control on the board shows, a `pages` node of its layout turns on, or an action or a `when` of the board uses, is not declared no more, nor given a starting value of another type, while that control, node, action or `when` is there. |

Each change meets the board as the changes before it left it, so a `set` or a `layout` may name an item that a `put`
before it puts. The call is read past the small line cap, as [board_apply](#board_apply) is: its tables hold 250,000
cells together, its layouts 1,048,576 bytes of JSON together, and it holds at most 1,000 changes
([Content and limits](#content-and-limits)). A patch that leaves the board as it was makes no revision: the answer
says `changed: false` and the revision as it was. Since 0.1.0 (canvas #82), the answer to a patch that changed the
board says, as `cut`, which of the items it put show their content in part, as [board_apply](#board_apply)'s does:
an item's last put in the patch counts, and one the patch removes again is not named. Values that start again in a patch that leaves the document as it
was, such as a name declared no more and then declared again, are no revision either, as with `reset_state`.
`"show": true` brings the board's tab to the front once the patch is made, as for [board_apply](#board_apply), and
since 0.1.0 `"transient": true` makes its revision a refresh, as for [board_apply](#board_apply). A
patch changes a board the session has; one it does not have is `no_such_board`, and [board_apply](#board_apply) or
[board_new](#board_new) makes one. A changed caption:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_patch", "board": "compare", "changes": [{"set": {"item": "after", "caption": "0.26.3"}}]}}
{"ok": true, "result": {"board": "compare", "revision": 2, "changed": true}}
```

A third figure, named by its hash, beside the two, and a new title:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_patch", "board": "compare", "changes": [{"put": {"id": "next", "caption": "0.26.4", "content": {"kind": "image", "hash": "5f1c0e9a7b3d2c4e6a8b0d1f3e5c7a92"}}}, {"layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}, {"item": "next"}]}]}}, {"title": "Three builds"}]}}
{"ok": true, "result": {"board": "compare", "revision": 3, "changed": true}}
```

A region of a figure marked, with its words, and the frame taken off another, so that the person sees what the agent
means:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_patch", "board": "compare", "changes": [{"set": {"item": "after", "marks": [{"at": [120, 80], "size": [64, 48], "label": "the crack"}]}}, {"set": {"item": "before", "mark": null}}]}}
{"ok": true, "result": {"board": "compare", "revision": 4, "changed": true}}
```

The canvas checks every change before it changes anything. A patch with problems changes nothing and answers
`bad_document` with every problem it found, each at its change, `changes[1]` for the second
([Failures, by example](#failures-by-example)). Each change is checked as if those before it had worked, so that a
put with a problem is not told again as a problem of a later change that names its item.

`canvas board patch <board> --file <patch>` reads the list of changes, or the request without its `command` and
`board`, `{"changes": [...]}`. A put's content may give `file` in place of its own field, as in `canvas board apply`,
and only the files the store lacks are sent, before the patch; a patch that names no file is one call. It checks each
change as far as that can be told without the board, and answers `bad_document` before anything goes out; what needs
the board, whether an item is there and whether an image decodes, the canvas checks. `--show` asks for `show`, and
`--snapshot <path>` draws the board to that file once it is patched and adds `snapshot` to the result, as for
`canvas board apply`. `canvas item put`, `canvas item remove` and `canvas layout set` stay: each is a patch of one
change, with an answer of its own.

### board_list

The session's own boards, in the order their tabs stand:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_list"}}
{"ok": true, "result": {"boards": [{"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "items": 3}]}}
```

With `all`, every board with its session. It needs no session then:

```json
{"protocol": 1, "request": {"command": "board_list", "all": true}}
{"ok": true, "result": {"boards": [{"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "items": 3}, {"board": "plan", "session": "s2", "title": "Road layout", "revision": 2, "items": 1}]}}
```

Since 0.1.0 (canvas #34), `search` lists only the boards that hold each of its words, case aside: in the session's
name, the board's id or title, an item's id, title or caption, an image's `alt` or a table's columns, a note's text,
or the words of a text, a Markdown source, a styled text or a code view, as the store keeps them. Words are what
whitespace parts; a search with none lists every board, and one past 1,024 bytes is `too_large`. So a later agent
session finds yesterday's board on its desk, or with `all` on another desk, by what it shows:

```json
{"protocol": 1, "request": {"command": "board_list", "all": true, "search": "hair shine"}}
{"ok": true, "result": {"boards": [{"board": "review", "session": "avatar", "title": "Hair, 0.26.2", "revision": 4, "items": 5}]}}
```

`canvas board list --search <words>` sends it, with `--all` for every desk; a canvas older than the field is refused
before the call is sent, with the hint to restart it.

Since 0.1.0 (canvas #33) a board the person pinned says `"pinned": true`, and one the person archived, which has no
tab, `"archived": true`; each is left out when false ([Keeping boards](#keeping-boards)). An archived board keeps
its place in the list:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_list"}}
{"ok": true, "result": {"boards": [{"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "items": 3, "pinned": true}, {"board": "old", "session": "s1", "title": "Last week", "revision": 14, "items": 9, "archived": true}]}}
```

### board_get

A board at its latest revision, or at `revision`. The canvas keeps revisions on disk, and an earlier one reads
back from there as it was; since 0.1.0 it keeps a board's first, its latest and the newest 100 its agent authored
([Keeping boards](#keeping-boards)), and one it keeps no more, like a revision past the latest, is
`no_such_revision`. Since 0.1.0 it answers the board's
`clocks`, `tracks` and `transitions` as its document gives them, each left out when it has none. A board whose document declares a
[state](#state) gives it in `state`, each name with its starting value; its values now are
[state_get](#state_get)'s, as they are no revision. Since 0.1.0 a board that holds a sound item gives `sound`, how its
sound stands now, at any revision: `allowed`, whether sound is allowed on it, by the person or by the settings file,
and `sounding`, the ids of its sound items that play, in the order they started ([Sound](#sound)):

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_get", "board": "plan", "revision": 6}}
{"ok": true, "result": {"board": "plan", "session": "s1", "title": "The plan", "revision": 6, "layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}]}]}, "items": [{"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "hash": "4a7d1ed414474e40c3b2a19f0e5d6c7b", "size": 36}}, {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "format": "png", "size": 48213, "width": 1280, "height": 800, "alt": "the old hair, side view"}}, {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788", "format": "png", "size": 51022, "width": 1280, "height": 800}}]}}
```

Since 0.1.0, `canvas board get <board> --document`, with `--revision` if it likes, writes the board as the document
`canvas board apply` reads (canvas #93), to edit and apply again, as a later session that picks a desk up does: its
`title`, its `items` as they were put, each content the store holds named by its `kind` and `hash` alone, an image's
with its `alt`, and a sound, a 3D view, a feed and a control as they were put, without what the canvas read of them;
its `layout`, and the `state`, `keys`, `when`, `clocks`, `tracks` and `transitions` its document gives, each left out
when it has none. The board's id, session, revision and `sound` are no part of it. The command line writes it from
the canvas's answer, so a canvas of an older build gives it too; a board with a field the command line does not know,
from a canvas of a newer build, is refused as `internal` rather than written without it, as an apply of the document
would take that field off the board. Applied to the board as it is, the document sends no file and makes no revision.
With `--out <path>` as well, it writes the document to that file whole, one key a line, so that an agent edits a part
of it in place rather than writing it all again, and answers `path`, `board` and the `revision` the file holds;
`--out` without `--document` is `bad_arguments`. A document that is `board_get`'s answer instead, or names a content
as the answer describes it, is refused as `bad_document`, with a hint that names `--document`, and the whole answer of
`--document` with one that says to apply its `result` alone:

```json printed
{"ok": true, "result": {"title": "The plan", "items": [{"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "hash": "4a7d1ed414474e40c3b2a19f0e5d6c7b"}}, {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "alt": "the old hair, side view"}}, {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}], "layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}]}]}}}
```

### board_remove

Removes a board, with every revision of it. Removing one that is not there is no failure: it answers
`removed: false`.

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_remove", "board": "plan"}}
{"ok": true, "result": {"board": "plan", "removed": true}}
```

### board_show

Brings the board's tab to the front inside the canvas and marks it. It never raises the window over the person's
work. Since 0.1.0 a board the person archived comes back with its tab, as the "Boards" menu brings it back
([Keeping boards](#keeping-boards)); so does one an apply or a patch with `show` changes.

Since 0.1.0, `"full": true` brings it to the front and into the full view as well, and `"full": false` leaves the full
view; left out, the view stays as it is. The answer's `full` says whether the window shows the board in the full view
now, as the call left it; a canvas older than the field leaves it out.

The full view fills the canvas's window with the board in front, whichever it is: the tab bar hides, and with it the
toggle of the notes and the rating pair, and no full screen is asked of the window manager. A board whose layout has a
`pages` node that gives the `size` of its page ([Layouts](#layouts)) shows that node alone, the first such node in the
layout's order: its page laid out at that size in points and scaled to fit the window, letterboxed and centred, so that
a deck looks the same on any screen, on a letterbox darker than the page, with a line round the page. The scale is
the window's zoom, so that words stay sharp, and the person's own zoom comes back as the full view ends; the zoom
keys, Ctrl+Plus, Ctrl+Minus and Ctrl+0, do nothing while a page is fitted. A page taller than its size scrolls inside
it. Any other board shows its page as
the window always draws it, heading and all, at the person's zoom. Either way the board's keys, clicks and transitions
work as they do in the normal view, and F6 opens the panel of notes at the window's right, the page fitting what is
left.

The person turns the full view on with F5, or with the "Full view" button at the right end of the tab bar, and leaves
it with Escape, or F5 again; an Escape that ends the picking of a spot for a note, or takes the keyboard from a widget,
does only that. An agent's `board_show` of another board while the full view is on shows that board in it. The full
view ends as well when the board in front goes. [status](#status) says which board it shows, in `window`'s `full`.

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_show", "board": "plan"}}
{"ok": true, "result": {"board": "plan", "full": false}}
{"protocol": 1, "session": "s1", "request": {"command": "board_show", "board": "talk", "full": true}}
{"ok": true, "result": {"board": "talk", "full": true}}
```

### item_put

Puts an item on a board, replacing the item of the same id, which keeps its place. A put that changes nothing, the
same item put again, makes no revision: it answers `replaced: true` and the revision as it was. Since 0.1.0,
`"transient": true` makes its revision a refresh, as for [board_apply](#board_apply). Since 0.1.0 (canvas #82), the
answer says, as `cut`, when the item shows its content in part, as [board_apply](#board_apply)'s does:
`"cut": [{"item": "times", "rows": [500, 10000]}]` for a table of 10,000 rows. Markdown:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "plan", "item": {"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "markdown": "The hair round left **two** choices."}}}}
{"ok": true, "result": {"board": "plan", "item": "intro", "revision": 2, "replaced": false}}
```

An image, whose file is shortened here to its first 16 bytes:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "plan", "item": {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "image": "iVBORw0KGgoAAAANSUhEUg==", "alt": "the old hair, side view"}}}}
{"ok": true, "result": {"board": "plan", "item": "before", "revision": 3, "replaced": false}}
```

A table:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "plan", "item": {"id": "times", "content": {"kind": "table", "columns": ["build", "seconds", "gated"], "rows": [["0.26.1", 0.42, true], ["0.26.2", 0.19, null]]}}}}
{"ok": true, "result": {"board": "plan", "item": "times", "revision": 4, "replaced": false}}
```

The same image on another board, named by its hash, which [content_put](#content_put) answered: nothing but the
hash travels, and the board holds the item as if the file had come in the call. A sound's file is always named so, and
`canvas item put --kind sound --file <path>` keeps the WAV or the OGG with `content_put` first, or past 16 MiB in
parts with `content_part` ([Sound](#sound)):

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "review", "item": {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "alt": "the old hair, side view"}}}}
{"ok": true, "result": {"board": "review", "item": "before", "revision": 2, "replaced": false}}
```

### item_remove

Removes an item from a board, and from its layout, with any row or column it leaves empty. Removing one that is not
there is no failure: it answers `removed: false` and leaves the revision as it was. A sound item that anything of the
board still names is `bad_document`, which says what names it ([Sound](#sound)).

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_remove", "board": "plan", "item": "times"}}
{"ok": true, "result": {"board": "plan", "item": "times", "revision": 5, "removed": true}}
```

### layout_set

Sets a board's layout. A `layout` of `null`, or none, goes back to the default, one column. Every item the layout
names must be on the board, and the value each `pages` node turns on must be a number the board's state declares
([Layouts](#layouts)). The layout the board has already makes no revision, and the answer gives the revision as it
was.

```json
{"protocol": 1, "session": "s1", "request": {"command": "layout_set", "board": "plan", "layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}]}]}}}
{"ok": true, "result": {"board": "plan", "revision": 6}}
```

### state_get

The values of the session's board's [state](#state) now: every one, or with `names` those it names, sorted by name.
A name the board's document does not declare is `no_such_state`, which names every such name asked for. `names`
holds at most 1,000 names, as many as a board declares; more are `too_large`. A board that declares no state
answers `{}`. Since 0.1.0, a call without `names` answers as well, in `clocks`, where each clock the board's document
declares stands: `playing`, `position` in beats and `tempo`, left out while the clock is held ([Clocks](#clocks));
a board that declares none answers no `clocks`.

```json
{"protocol": 1, "session": "s1", "request": {"command": "state_get", "board": "song"}}
{"ok": true, "result": {"board": "song", "state": {"bpm": 120, "key": "A minor", "loop": false}}}
{"protocol": 1, "session": "s1", "request": {"command": "state_get", "board": "song", "names": ["bpm"]}}
{"ok": true, "result": {"board": "song", "state": {"bpm": 120}}}
```

`canvas state get <board> [<name>...]` asks for the names it is given, or with none for every value.

### state_set

Sets values of the session's board's [state](#state), together or not at all. Each name must be one the board's
document declares, and each value of the type of the name's starting value: values with problems change nothing,
and the call answers `bad_document` with every problem found, each at its value, `values.bpm` for `bpm`
([Failures, by example](#failures-by-example)). Values that would leave the texts of the board's values past
1,048,576 bytes together are refused, `too_large`, at `values`. Values are no revision: the answer says whether a
value changed, and values set to what they are already change nothing and write nothing. The canvas keeps the values
on disk before it answers, and leaves the board's tab unmarked. A value it changes that a `when` of the board
follows runs that `when`'s actions in the same frame, before the answer, by `agent` ([Actions](#actions)); the values
those actions change are written as the person's changes are. The call is read past the small line cap, as
[item_put](#item_put) is, so that long text values fit in it.

```json
{"protocol": 1, "session": "s1", "request": {"command": "state_set", "board": "song", "values": {"bpm": 120, "key": "A minor"}}}
{"ok": true, "result": {"board": "song", "changed": true}}
```

`canvas state set <board> bpm=120 "key=A minor"` reads each `NAME=VALUE` word as the type of its name, which it
asks the canvas for first with [state_get](#state_get): a number, `true` or `false`, or text, which is the rest of
the word after its first `=`, as written. A word that does not read as its name's type is refused before the values
are sent. `--file <path>` or `--stdin` reads the values as JSON in place of words, such as
`{"bpm": 120, "key": "A minor"}`, and sends each as it is typed there.

### clock

Since 0.1.0. Seeks a clock of the session's board, or plays, pauses or flips it, or both, the seek first, as a
`clock` action does ([Clocks](#clocks)), and answers the clock as it stands once the call is done: `playing`,
`position` in beats, and `tempo`, left out while the clock is held. `seek` is a position in beats, a number within
1,000,000 either side of 0, and `transport` is `play`, `pause` or `toggle`, which plays a clock that stands and pauses
one that runs. A call with neither, or with a seek out of range, is `bad_request`, and a clock the board's document
does not declare `no_such_clock`. A clock's run is the board's state: the call makes no revision, marks no tab and
records no event; the canvas keeps where the clock stands on its disk as [Clocks](#clocks) says.

```json
{"protocol": 1, "session": "s1", "request": {"command": "clock", "board": "song", "clock": "song", "seek": 12, "transport": "pause"}}
{"ok": true, "result": {"board": "song", "clock": "song", "playing": false, "position": 12, "tempo": 90}}
```

`canvas clock <board> <clock> play`, `pause` or `toggle` sends a transport, and `canvas clock <board> <clock> seek
<beats>` a seek; a position below 0 cannot be given on the command line, where a word that begins with `-` is an
option.

### content_put

Keeps a content in the canvas's store and answers its `hash` and `size`, so that items name it by its hash from then
on, on any board, without sending it again. `bytes` are the content as the store keeps it for its kind, in base64: a
text's or a Markdown source's UTF-8, an image's file, a table as the JSON object of its `columns` and `rows`. The
canvas checks them as a kind when an item names them, not here. A content the store holds already is not written
again, and a copy of it the disk spoiled is mended. The store is the canvas's, not a session's, so it needs no
session. An image, its file shortened here to its first 16 bytes:

```json
{"protocol": 1, "request": {"command": "content_put", "bytes": "iVBORw0KGgoAAAANSUhEUg=="}}
{"ok": true, "result": {"hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "size": 48213}}
```

`canvas content put --kind <kind>` reads a file or stdin as `canvas item put` does, a table from CSV or JSON, and
sends it as the kind's content is kept; a sound, since 0.1.0, as its WAV or OGG file is, once its header reads
([Sound](#sound)). A content past 16 MiB, an image, a sound or a model of up to 256 MiB, it sends in parts with
[content_part](#content_part), and prints the same answer.

### content_part

Since 0.1.0 (canvas #60). Puts one part of a content too large for a [content_put](#content_put), an image's file, a
sound's or a model's of up to 256 MiB, and answers where the put stands, whatever the part did: the whole's `hash` and
`size`, and `received`, how many of its bytes, from the first, the canvas holds. `hash` and `size` are the whole
content's, which the client knows before it sends a byte; `offset` is where the part goes, and `bytes`, 1 to 16 MiB in
base64, its bytes. A part at `offset` equal to `received` is added; any other is not taken, and the answer says where
to go on. So a client that lost an answer carries on from `received`, and so does a second client that puts the same
content at once: as each part goes at `received`, the two write one file. Once `received` is `size`, the whole is in
the store, checked against its hash, and an item names it by its hash as one that `content_put` kept. A content the
store holds already answers `received` equal to `size` at once. It needs no session.

The canvas hashes the parts as they come, and keeps them aside until the last, which moves the whole into place. A
`size` of 0, or a part that is empty or ends past `size`, is `bad_request`; a `size` past 256 MiB, a part past 16 MiB,
or a fifth put while four are under way, `too_large`. The first part of a put reserves its whole `size` in the store,
before a byte is written, so that two puts never both pass the store's cap: a store without room for it is
`store_full`. Parts that do not make the content of their hash are `bad_content`, and the put is dropped; so is a put
the canvas was making when it stopped, and a put whose client sent no part for 600 seconds, at the next put of any
kind, a `content_put`, a part of any put, or a content an `item_put`, a `board_apply` or a `board_patch` carries,
which frees the room it reserved. A client that keeps sending parts keeps its put, however slowly. A part that ends
short of `size`, such as a last part of a client that miscounted, leaves `received` short of it: the put waits for the
rest, or is dropped when idle. A put is named by its `hash` and its `size` together: a part that says another `size`
than a put of its hash under way starts a put of its own, which reserves its size too, so that a client that gave a
wrong size never blocks one that gives the right one; the wrong one never ends, and is dropped when idle. A whole
`content_put` of a content whose put in parts is under way ends that put, its room the whole's, and its next part
answers `received` equal to `size`. A model of 50 MiB, each part shortened here to a few bytes: its first, its last,
and the first again from a client that lost the last answer:

```json
{"protocol": 1, "request": {"command": "content_part", "hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "offset": 0, "bytes": "Z2xURgIAAAA="}}
{"ok": true, "result": {"hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "received": 16777216}}
{"protocol": 1, "request": {"command": "content_part", "hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "offset": 50331648, "bytes": "AAAAAA=="}}
{"ok": true, "result": {"hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "received": 52428800}}
{"protocol": 1, "request": {"command": "content_part", "hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "offset": 0, "bytes": "Z2xURgIAAAA="}}
{"ok": true, "result": {"hash": "6d2f0c1e8a9b47d3a5e4f60718293a4b", "size": 52428800, "received": 52428800}}
```

The command line sends a content past 16 MiB so, in parts of 16 MiB, each at the `received` of the answer before. A
part sent at `received` is always taken, and a put the canvas dropped answers 0, where the next part is taken, so a
canvas whose `received` does not move forward twice in a row has a bug: the command line stops sending, and answers
`internal` of its own, with the hint to report it; what the canvas holds of the put is dropped when idle. A canvas
from before `content_part`
refuses the request; the command line then answers `older_canvas`, with the hint to restart the canvas from its own
build.

### content_has

Which of `hashes` the canvas's store lacks, each once, in the order asked: the contents to send with
[content_put](#content_put) before items name them. A copy the disk spoiled counts as lacking, so that the client
sends it again. It needs no session.

```json
{"protocol": 1, "request": {"command": "content_has", "hashes": ["b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "0e7d91c4b2f35a6819e2d3c4b5a69788"]}}
{"ok": true, "result": {"lacking": ["0e7d91c4b2f35a6819e2d3c4b5a69788"]}}
```

### content_get

Since 0.1.0 (canvas #81). Reads a content of the canvas's store back by its `hash`: what the person handed over, which
a `handed` event names ([Content from the person](#content-from-the-person)), or any other content the store holds.
The answer carries the whole's `size`, the `offset` it reads from, 0 when the call gives none, and `bytes`, in base64:
at most 16 MiB of the content from there. A client reads a larger content part by part, each call from where the
bytes of the last ended, until they reach `size`; a call at `size` answers no bytes. The canvas reads a part without
the rest, so the client checks the whole against the hash it asked for. The store is the canvas's, not a session's,
so it needs no session: who knows a hash reads the content, as who has the socket reads every board. A hash the store
does not hold is `no_such_content`, and an `offset` past `size` `bad_request`. A text of the person's, 12 bytes:

```json
{"protocol": 1, "request": {"command": "content_get", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}
{"ok": true, "result": {"hash": "0e7d91c4b2f35a6819e2d3c4b5a69788", "size": 12, "offset": 0, "bytes": "TGVzcyBzaGluZS4K"}}
{"protocol": 1, "request": {"command": "content_get", "hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "offset": 16777216}}
{"ok": true, "result": {"hash": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "size": 16777232, "offset": 16777216, "bytes": "iVBORw0KGgoAAAANSUhEUg=="}}
```

`canvas content get <hash> --out <path>` reads the parts, checks the whole against the hash, and writes it to the
file: beside it as the parts come, and into its place once it is whole and matches, a file there already replaced. It
prints the file's absolute path with the content's hash and size, so that the bytes never pass through the agent's
context. Without `--out` it prints a text in UTF-8 of at most 65,536 bytes as `text`, and asks for `--out` for
anything else. A content that does not match its hash is `bad_content`, and no file is left; against a canvas from
before `content_get` the command line answers `older_canvas`.

### snapshot

Renders a board, or with `item` one item of it, off screen to a PNG, when it is asked and at no other time. The board is
drawn as the window draws the board in front, without the tabs: its heading, the line that says where it comes from, and
its items as its layout places them, from the top, with the page of each `pages` node that the board's values say, and
each scrolling region from its top. One item is drawn alone, with its title and caption, in the picture's height: a feed
fits it, its field whole at its foot. The picture is drawn at the window's scale, so that its text is as large as the
person sees it, and in the window's theme, at `size` (16 to 4096 pixels a side) or, when none is given, at the window's
size, each side at most 4096: 1280x800 when the window reports none, as a minimized one may. It shows the board as it
was when the call came, and it works while the window is covered or minimized. It draws none of what the window shows of
how the board stands with its agent: no word on listening under the title, no ring or check, and no "sent" or "read"
([Sent and read](#sent-and-read)).

Pictures are taken one at a time, in the order they came. While one is taken, the window draws at most 20 times a
second, so that the picture's frames go at the pace the machine draws them, not the screen's (canvas #91). One that
cannot be drawn within 20 s of its call is refused with `internal`, and one whose PNG would pass the content cap with
`too_large`. A canvas without a window or a renderer (`CANVAS_HEADLESS=1`, which is for tests) draws nothing and refuses
every snapshot with `internal`, saying so. One started with `CANVAS_HEADLESS=render`, for tests that look at pixels,
renders without a window: its pictures are what a window of their size would show, at 1 pixel per point and in the dark
theme, and 1280x800 when the call names no size, or the size that `CANVAS_RENDER_SIZE` gave it, such as `320x200`. The
canvas keeps no copy. The answer carries the PNG, shortened here, the revision it shows, and, since 0.1.0, `drawn_at`:
when the picture's pixels came back from the GPU, before the PNG was written, in microseconds since the Unix epoch by
the system's real-time clock. It is when the frame that shows the board was drawn, which a client on the same machine
can hold against its own clock to tell how long a change took to be seen (canvas #47); a canvas from before it leaves it
out. While pictures are taken, the window itself draws only every 50 ms, and may show a change up to that much later
than its picture does.

```json
{"protocol": 1, "session": "s1", "request": {"command": "snapshot", "board": "plan", "size": {"width": 1280, "height": 800}}}
{"ok": true, "result": {"png": "iVBORw0KGgoAAAANSUhEUg==", "width": 1280, "height": 800, "revision": 6, "drawn_at": 1765400000125000}}
```

The command line writes the PNG to the file it was given and prints, in place of that answer, the file's absolute
`path` with the rest, `drawn_at` too when the canvas gave it, so that the picture's bytes never reach the agent's
context:

```json printed
{"ok": true, "result": {"path": "/home/me/work/plan.png", "width": 1280, "height": 800, "revision": 6, "drawn_at": 1765400000125000}}
```

Since 0.1.0 (canvas #51), `moments` draws the board as it would stand at moments of its clocks and with values of its
state, without moving the board the person sees: an agent cannot watch a board move, and reads a movement from
pictures. It holds 1 to 16 moments, each an object of:

| Field | What |
| --- | --- |
| `clocks`, optional | Positions in beats, by the name of a clock the board's document declares, each within 1,000,000 either side of 0, taken as a seek takes one: a loop wraps it, and one below 0 is a count-in ([Clocks](#clocks)). A clock left out stands where it stands as the call comes. |
| `state`, optional | Values of the board's [state](#state), by name, each of its name's type, as [state_set](#state_set) gives them. A name left out has the value it has as the call comes. |

A moment is the board as it would stand then: its values with the moment's in place, and its clocks at the moment's
positions, each playing or not as it is; its tracks follow those positions, its live properties those values, and its
transitions are drawn as they end ([Tracks and transitions](#tracks-and-transitions)). No cue runs: a value a cue would
have set is the one the state holds, so what should follow a clock is a track, not a cue that sets a value. Nothing of
it reaches the board: no value changes, no clock moves, and the call makes no event and no revision. A clock's tempo
that follows the state follows the moment's values.

One moment gives one picture, of the call's size, as a call without `moments` does. Two or more give one picture with a
frame for each, in their order, left to right in rows: as many a row as fit in 4,096 pixels, each frame of the call's
size under a band of one line, 22 points high at the window's scale, that names its moment in the theme's text colour,
such as `song 8, bar=2`: each clock with its position as the call gave it, then each name with its value, or `now` for a
moment that gives neither. Its words are one line: a line end or another control character in them is a space, and past
120 characters they are cut to their first 117 and `...`. What of the last row no frame takes has the band's colour. A
strip whose picture would pass 4,096 pixels a side is `too_large`, before anything is drawn. Each frame is drawn and
read back on its own, one after another, by the same off-screen camera, so that a strip of 16 costs 16 frames' drawing,
all within the 20 s of one picture. The answer adds `moments`, their count, and for two or more `frames`: where each
frame's picture of the board is, its `x` and `y` in the picture's pixels from its top left, its `width` and `height`,
the `band` pixels above it, and the band's `words`, in the order of the moments.

The moments are checked as the call comes, each problem at its place, which leads the failure's message, the first found
failing: none, `bad_request` at `moments`; past 16, `too_large` at `moments[16]`, whatever it holds; a position out of
range, `bad_request` at `moments[2].clocks.song`; a clock the board's document does not declare, `no_such_clock`; a name
its state does not declare, `no_such_state` at `moments[0].state.bar`, and a value of another type, `bad_request`; a
text past its cap, and the board's values with a moment's in place past 1,048,576 bytes of text together, `too_large`.
The moments travel in the call, and their values share the 1,048,576 bytes of its line ([limits](#content-and-limits)):
`canvas snapshot` puts each `--state` value in every moment, so that 16 moments hold it 16 times.

A playhead's progression at three moments, each frame 320x200:

```json
{"protocol": 1, "session": "s1", "request": {"command": "snapshot", "board": "song", "size": {"width": 320, "height": 200}, "moments": [{"clocks": {"song": 0}}, {"clocks": {"song": 8}, "state": {"part": 1}}, {"clocks": {"song": -4}}]}}
{"ok": true, "result": {"png": "iVBORw0KGgoAAAANSUhEUg==", "width": 960, "height": 222, "revision": 1, "drawn_at": 1765400000125000, "moments": 3, "frames": [{"x": 0, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 0"}, {"x": 320, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 8, part=1"}, {"x": 640, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song -4"}]}}
```

`canvas snapshot <board> --out <path> --at <clock>=<beats> --at ... --state <name>=<value> ...` asks for one moment for
each `--at`, the clock at that position, and a bare `--at <beats>` names the board's one clock, which the command line
asks the canvas for with a [state_get](#state_get) first: on a board of no clock or of several it is `bad_arguments`.
Each `--state` puts a value in place in every moment, read as its name's type as `canvas state set` reads it, and
with no `--at` it gives the one picture its values. `--snapshot` of `canvas board apply`, `canvas board patch` and the
kit's commands draws the board as it stands. The command line prints, with the file, what the canvas added:

```json printed
{"ok": true, "result": {"path": "/home/me/work/song.png", "width": 960, "height": 222, "revision": 1, "drawn_at": 1765400000125000, "moments": 3, "frames": [{"x": 0, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 0"}, {"x": 320, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 8, part=1"}, {"x": 640, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song -4"}]}}
```

Since 0.1.0 (canvas #57), `"full": true` draws the board as the full view ([board_show](#board_show)) would draw it,
whatever the window shows: a board whose layout has a `pages` node that gives the `size` of its page shows that node
alone, the first such node in the layout's order, its page laid out at that size in points and scaled to fit the
picture, letterboxed and centred where the picture's shape is another, as the full view fits it to the window. The band
that asks the person to allow sound is theirs, and is not drawn. A page of 1280x720 points fills a picture of 1920x1080
at 1.5 pixels a point. Any other board, and an item asked for with `item`, is drawn as without it. With `moments`, each
frame shows the page at its moment. A canvas from before it does not name `full` in its description's `snapshot`, and
the command line refuses `canvas snapshot --full` for it before sending, with the hint to restart it.

```json
{"protocol": 1, "session": "s1", "request": {"command": "snapshot", "board": "talk", "size": {"width": 1920, "height": 1080}, "full": true}}
{"ok": true, "result": {"png": "iVBORw0KGgoAAAANSUhEUg==", "width": 1920, "height": 1080, "revision": 4, "drawn_at": 1765400000125000}}
```

Since 0.1.0 (canvas #82), `"look": true` adds `items` to the answer: what the picture shows of each item, in words, so
that an agent learns what the person sees without reading a picture. [board_get](#board_get) says what was put; only
a board that is drawn says where an item is, whether the first screen shows it, and how much of a long content it
shows. `items` holds an object for each item of the board, in the board's order, or for the one item of `item`:

| Field | What |
| --- | --- |
| `id` | The item. |
| `at`, optional | Where the picture drew it, its title and caption with it: x and y of its top left corner from the picture's, then its width and height, in the picture's pixels. A place can reach past the picture. Left out for an item the picture did not draw: one whose `shown` is false, one on a page of a `pages` node that is not in front, one the layout does not place. |
| `seen` | How much of that place is in the picture, and in the region that scrolls it, if one does: `all`, `part`, or `none`, as for an item further down than the picture reaches and for one that is not drawn. |
| `cut`, optional | What the item leaves out of its content: `rows`, how many of a table's rows it shows and how many the table has; `chars`, how many characters of a text, a Markdown document or a styled text it shows, with `more_bytes`, how many bytes of UTF-8 follow them; `blocks`, how many of a document's blocks it draws and how many its characters make. Left out when the item shows all it has, and while its content is not ready. |
| `drawn` and `pixels`, optional | For an image the picture drew: the width and height its picture is drawn at, in the picture's pixels, and the width and height of its file, which together say how far it is scaled. |

An item shows the first 100,000 characters of a text, of a document and of a styled text, the first 2,000 blocks of a
document, and of a table as many rows as make 2,000 cells with its columns' names, 500 at most and one at least: 500
of a table of three columns, 199 of one of ten. The store keeps the content whole, and the item says how much more
there is. A live `text` or `markdown` is told of as what it gives. The smaller cuts are not told, each of which the
item marks with "…": a cell of a table past 200 characters, a line of a code view past 2,000, and a title, a caption
or an image's words past 500. A look is of one picture: with two `moments` or more it is `bad_request`. It costs the
canvas a picture all the same, so the answers to [board_apply](#board_apply), [board_patch](#board_patch) and
[item_put](#item_put) say the `cut` of what they put on their own.

```json
{"protocol": 1, "session": "s1", "request": {"command": "snapshot", "board": "builds", "look": true}}
{"ok": true, "result": {"png": "iVBORw0KGgoAAAANSUhEUg==", "width": 1280, "height": 800, "revision": 1, "drawn_at": 1765400000125000, "items": [{"id": "intro", "at": [8, 59, 1264, 54], "seen": "all"}, {"id": "builds", "at": [8, 116, 1264, 10565], "seen": "part", "cut": {"rows": [500, 10000]}}, {"id": "log", "at": [8, 10684, 1264, 93812], "seen": "none", "cut": {"chars": 100000, "more_bytes": 28000}}, {"id": "end", "at": [8, 104499, 1264, 23], "seen": "none"}]}}
```

`canvas look <board>` asks for it and prints the words alone, with the picture's size and the board's revision: no
file is written, and the picture's bytes never reach the agent's context. It takes `--item`, `--size`, `--state`,
`--full` and one `--at`, as `canvas snapshot` does. `canvas snapshot --look` adds `items` to what it prints beside the
file. A canvas from before it does not name `look` in its description's `snapshot` and refuses the call as one it
cannot read, which the command line prints as `older_canvas`, with the hint to restart it.

```json printed
{"ok": true, "result": {"board": "builds", "revision": 1, "width": 1280, "height": 800, "items": [{"id": "intro", "at": [8, 59, 1264, 54], "seen": "all"}, {"id": "builds", "at": [8, 116, 1264, 10565], "seen": "part", "cut": {"rows": [500, 10000]}}, {"id": "log", "at": [8, 10684, 1264, 93812], "seen": "none", "cut": {"chars": 100000, "more_bytes": 28000}}, {"id": "end", "at": [8, 104499, 1264, 23], "seen": "none"}]}}
```

`canvas export` is built on these pictures. `--pages` takes each page of a deck whole, as the full view shows it, to a
PNG of its own, and with `--pdf` puts them together in one PDF; `--frames` takes an animation at a rate of frames a
second, each picture a moment of the board's clock at its time, and with `--video` puts them together by `ffmpeg`.
`canvas help export` says how.

### events

The session's events after `since`, oldest first, at most 1,000 and 1 MiB of JSON a page. `next` is what to pass as
`since` next time: the last event's `seq`, or `since` itself when there is none, so a client reads the log page by
page from `since` 0 and then waits at its end. `dropped` counts the events after `since` that the log let go unread,
as it keeps only the newest. A `since` past the newest event, which a client can hold only when the canvas's log
was cleared, reads as 0, so that no event is missed, and `next` follows it.

When there are none, the call waits up to `wait_secs` for one, 110 at most; a larger wait is taken as 110, and 0
answers at once. The first event of the session answers every call of the session that waits, in the frame the event
happens, each with the page after its own `since`. A call that sees no event is answered at its deadline with the
page it would have had at once, which holds no event. A call that waits costs the canvas no frame and no timer. A call
whose caller closes its end of the connection, even only its sending side, as `socat` does after a call, no longer
counts as listening ([Sent and read](#sent-and-read)), and is still answered as before: a caller that closed only its
sending side reads its page, and for one that closed the whole connection the canvas's write fails, which gives the
agent nothing.

Two fields more, since 0.1.0, both optional ([Sent and read](#sent-and-read)):

| Field | What |
| --- | --- |
| `peek` | `true` to read the page without giving its events to the agent: they stay unread on the person's board. A peek still counts as listening while it waits, and its answer as a look. `false` when not given. |
| `until` | The newest event the page may hold: it ends with the event numbered `until`, or before it. A call that waits, whose `until` is the log's newest event or older, waits for nothing and is answered at once. No end when not given. |

```json
{"protocol": 1, "session": "s1", "request": {"command": "events", "since": 41, "wait_secs": 100}}
{"ok": true, "result": {"events": [{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}], "next": 42, "dropped": 0}}
{"protocol": 1, "session": "s1", "request": {"command": "events", "since": 42, "wait_secs": 1}}
{"ok": true, "result": {"events": [], "next": 42, "dropped": 0}}
{"protocol": 1, "session": "s1", "request": {"command": "events", "since": 40, "wait_secs": 0, "peek": true}}
{"ok": true, "result": {"events": [{"seq": 41, "time": 1765400000.0, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "stop", "label": "Stop"}}, {"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}], "next": 42, "dropped": 0}}
{"protocol": 1, "session": "s1", "request": {"command": "events", "since": 41, "until": 42}}
{"ok": true, "result": {"events": [{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}], "next": 42, "dropped": 0}}
```

`canvas events [--since N] [--wait S]` sends it for the session and prints the page as it came; a `--wait` over 110
is refused, `bad_arguments`, before anything is sent.

### watch

Follows the session's events as they come, on a connection that stays open: what an agent harness's monitor reads,
and what a helper listens on. The first line back is the answer: `since`, the `since` the watch starts after, which
is the one asked for, or 0 when that is past the newest event, as for [events](#events); and `dropped`, how many of
the events after it the log let go unread. Then the canvas sends one line per event, each the event as an `events`
page holds it: first the events after `since` that the log still keeps, oldest first, then each new event of the
session, in the frame it happens, with no poll between. A watch sees only its own session's events. It costs the
canvas no timer and no frame while nothing happens.

A watch ends in one of these ways, and watching again from the last `seq` read misses no event the log still keeps:

- The canvas held more than 1,000 new events for it that its connection could not send yet, as when its reader reads
  more slowly than they come, or not at all: the connection sends the events it held, then a last line that fails
  with `fell_behind`, and closes.
- Its caller closed its sending side of the connection, as `socat` and many helpers do after a call: the connection
  sends the events it has so far, then a last line that fails with `bad_request`, and closes. A watch needs the
  connection open both ways while it lasts. Closing the whole connection ends the watch the same way, with nobody
  left to read that line.
- The canvas ended: no line more, and `canvas watch` says `not_running`.

A watch whose reader has gone is dropped at once, without holding up the canvas, and no longer counts in
[status](#status)'s `watchers`. A reader that stops reading holds only its own connection's thread, until it reads
again, closes the connection or the canvas ends. At most 64 watches are open at once, of every session: one more is
refused with `too_large`, and a watch must end first.

```json
{"protocol": 1, "session": "s1", "request": {"command": "watch", "since": 41}}
{"ok": true, "result": {"since": 41, "dropped": 0}}
{"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "play", "label": "Play"}}
{"seq": 43, "time": 1765400004.5, "session": "s1", "board": "song", "by": "person", "kind": "press", "payload": {"item": "stop", "label": "Stop"}}
{"ok": false, "error": {"code": "fell_behind", "message": "the watch fell behind, as the canvas held 1,000 events for it that it could not send yet, and ends; the last event it sent was 43", "hint": "read the lines as they come, and watch again from the last `seq` read, with `canvas watch --since <seq>`"}}
```

`canvas watch [--since N]` sends it for the session and prints each line as it comes, flushed: the answer, then one
event a line, until the watch ends. A watch that ends with a last line prints it, and exits with 1; one that ends with
the canvas, with no line more, prints a `not_running` failure of the command line's own, and exits with 1. A harness
that can only run a command to its end uses `canvas events --wait` instead.

### note_add

Writes a note on a board as the session's agent, and answers its number ([Notes](#notes)). `text` is what it says;
`item` puts it on an item, and `item` with `point` at a pixel of an image item, `[x, y]` in the stored image's own
pixels; since 0.1.0, `item` with `at` at a point of a scene item, `[x, y, z]`, in the space of the node `node` names,
or in the scene's own without one, as a click's `send` gives them ([3D views](#3d-views)); `to` answers another note,
by its number, and takes that note's place, so it gives none of `item`, `point` and `at`. The canvas checks in this
order:

1. The note's own shape: a blank text is `bad_content`, a text past 4,096 bytes `too_large`, and a `point` or an `at`
   without an `item`, a `node` without an `at`, a `point` with an `at`, or a `to` with `item`, `point` or `at`,
   `bad_request`.
2. The board: `no_such_board`.
3. What the note names: a `to` that names no note of the board is `no_such_note`, an `item` the board does not have
   `no_such_item`, a `point` on an item that is no image, or past its pixels, `bad_content`, and an `at` on an item
   that is no scene, with a number past 1,000,000 in magnitude, as a node's `move` is held, so that its pin could
   never show, or with a `node` the scene does not have, `bad_content`. The command line refuses such an `at` before
   it calls, `bad_arguments`.
4. The cap: a board that holds 200 notes is `too_large`.

The note is kept on disk before the canvas answers. It makes no revision and no event, and marks the board's tab, as
[board_show](#board_show) does, without bringing it to the front. An answer to the person's note 1, and a note at
another pixel:

```json
{"protocol": 1, "session": "s1", "request": {"command": "note_add", "board": "review", "to": 1, "text": "Toned the highlight down by a third."}}
{"ok": true, "result": {"board": "review", "note": 2}}
{"protocol": 1, "session": "s1", "request": {"command": "note_add", "board": "review", "item": "after", "point": [412, 96], "text": "Is this the crack you mean?"}}
{"ok": true, "result": {"board": "review", "note": 3}}
{"protocol": 1, "session": "s1", "request": {"command": "note_add", "board": "review", "to": 9, "text": "Done."}}
{"ok": false, "error": {"code": "no_such_note", "message": "board `review` has no note 9", "hint": "`canvas note list review` lists the board's notes with their numbers"}}
```

`canvas note add <board> [--item <item> [--point <x>,<y> | --at <x>,<y>,<z> [--node <id>]]] [--to <n>] (--file <path> | --stdin)`
reads the text from a file or stdin, never from an argument, so that shell quoting cannot change what the person
reads, and checks the note's own shape as the canvas does, in the same order, before it sends anything.

### note_list

Every note of a board, oldest first: the person's, the stand-in's and the agents', each as [Notes](#notes) describes
it. A board's notes fit one answer.

```json
{"protocol": 1, "session": "s1", "request": {"command": "note_list", "board": "review"}}
{"ok": true, "result": {"board": "review", "notes": [{"note": 1, "by": "person", "time": 1765400012.5, "item": "after", "point": [240, 160], "text": "Less shine here."}, {"note": 2, "by": "agent", "time": 1765400031.25, "item": "after", "point": [240, 160], "to": 1, "text": "Toned the highlight down by a third."}, {"note": 3, "by": "agent", "time": 1765400040.75, "item": "after", "point": [412, 96], "text": "Is this the crack you mean?"}]}}
```

`canvas note list <board>` sends it.

### note_remove

Removes one of the agents' notes from a board, by its number, and answers whether there was one: removing a note that
is not there is no failure. A note of the person's, or of the stand-in's, is refused with `bad_request`, as the
person's words are theirs and only the person removes them, in the window. A note removed makes no event, and its
number is not given again.

```json
{"protocol": 1, "session": "s1", "request": {"command": "note_remove", "board": "review", "note": 3}}
{"ok": true, "result": {"board": "review", "note": 3, "removed": true}}
{"protocol": 1, "session": "s1", "request": {"command": "note_remove", "board": "review", "note": 1}}
{"ok": false, "error": {"code": "bad_request", "message": "note 1 of board `review` is the person's: the person's words are theirs, and only the person removes them, in the window", "hint": "answer it with a note of your own, with `canvas note add review --to 1`"}}
```

`canvas note remove <board> <n>` sends it.

### say

Adds a line of the session's agent to a feed of one of its boards, and answers the entry's number ([Chat](#chat)) and
`since`: the number of the session's newest event as the entry was made, which is the `next` an [events](#events) call
would have answered then. Read on from it with `canvas events --since`: the events after it are exactly those that came
after the entry, such as the person's reply. `item` is the feed, and `spans` its words, as a styled text's spans without
`link`. The canvas checks in this order:

1. The line's own shape: no spans, or only blank words, `bad_content`; more than 1,000 spans, or more than 16,384
   bytes of words together, `too_large`; a span with `link`, or one a styled text refuses, `bad_content`, with its
   place, such as `spans[2].color`.
2. The board: `no_such_board`.
3. The item: one the board does not have is `no_such_item`, and one that is no feed `bad_request`.

The entry is kept on disk before the canvas answers. It makes no revision and no event, and marks the board's tab, as
[board_show](#board_show) does, without bringing it to the front. A feed past 1,000 entries lets its oldest go, and
a board past 2 MiB of entries its oldest, whichever feed holds them.

```json
{"protocol": 1, "session": "s1", "request": {"command": "say", "board": "talk", "item": "chat", "spans": [{"text": "The build is green. "}, {"text": "Ship it?", "strong": true}]}}
{"ok": true, "result": {"board": "talk", "item": "chat", "entry": 1, "since": 0}}
{"protocol": 1, "session": "s1", "request": {"command": "say", "board": "talk", "item": "intro", "spans": [{"text": "Hello"}]}}
{"ok": false, "error": {"code": "bad_request", "message": "item `intro` of board `talk` is a text, not a feed", "hint": "`say` adds to a feed: put an item of the kind `feed` on the board, or name one it has"}}
```

`canvas say <board> [--item <feed>] (--file <path> | --stdin) [--spans] [--wait <secs>]` reads the words from a file or
stdin, never from an argument, plain text as one span, without the one line end it may end with, or, with `--spans`, a
JSON array of spans, and names the board's only feed when `--item` is not given: a board with no feed, or with several,
is `bad_arguments`, which names its feeds. With `--wait`, it waits up to that many seconds, at most 110, for the
person's next line in that feed after its own, read from the answer's `since` on, and prints it under `reply`, or
`null`, without moving the agent's own reading of the log on. `canvas chat <board>` makes a board of one feed with
`chat`, the item `chat`, titled "Chat" unless `--title` says otherwise; applying it again keeps the conversation.

### working

Since 0.1.0 (canvas #79). Says that the session's agent is at work, in a few words and for how long it expects to
be, or takes that back, and answers the session's line as it stands then, under `working`: its `words`, `since`,
when the agent said so, `secs`, how long it expects to work, and `until`, when the line goes by itself, twice `secs`
after `since`; both times in seconds since the Unix epoch, to the millisecond. `null` once the line is taken back.
The line under the title of each of the session's boards says it ([Sent and read](#sent-and-read)), which says too
what ends it: the session's next change, above all.

| Field | What |
| --- | --- |
| `words` | What the agent works on: 1 to 160 bytes of UTF-8 on one line, not blank. Left out, the session's line is taken back, and it is no failure when it had none. |
| `secs` | How long the agent expects to work, in seconds, 1 to 3,600; 60 when left out. Only with `words`. |

The canvas checks the words first: more than 160 bytes are `too_large`, and blank ones, or ones with a line end or
another control character, `bad_content`. Then the time: 0, or more than 3,600, is `bad_content`. A call with `secs`
and no `words` is `bad_request`. A call it refuses leaves the line as it was. An agent that works for longer than it
said, or for more than an hour, says so again, and each call's line replaces the one before.

It is the agent's own line. It makes no event and no revision, marks no tab, plays no chime, and is kept in memory
only: a canvas that starts again has none. [status](#status) reports it in the session's `listening`.

```json
{"protocol": 1, "session": "s1", "request": {"command": "working", "words": "running the tests", "secs": 300}}
{"ok": true, "result": {"working": {"words": "running the tests", "since": 1765400030.25, "secs": 300, "until": 1765400630.25}}}
{"protocol": 1, "session": "s1", "request": {"command": "working"}}
{"ok": true, "result": {"working": null}}
{"protocol": 1, "session": "s1", "request": {"command": "working", "words": "one line\nand another"}}
{"ok": false, "error": {"code": "bad_content", "message": "the words of a `working` line hold a line end or another control character", "hint": "write the words on one line"}}
{"protocol": 1, "request": {"command": "working", "words": "running the tests"}}
{"ok": false, "error": {"code": "session_required", "message": "`working` needs a session, and the request names none", "hint": "pass --session with a name for this agent session, or set CANVAS_SESSION"}}
```

`canvas working <words> [--secs <secs>]` says it, the words as one argument, and `canvas working --done` takes it
back. Say it once the person's send is read and before work that takes more than a few seconds, and again as the
work moves on to something else; the answer needs no call to end it, as it is the session's next change.

### stand_in

For tests: input in the person's place, so that a test presses, drags and types through a board's controls, scrolls its
scrolling regions, writes notes, rates the board, sends lines in a feed, allows sound and hands a content over, as the
person would. Only a
canvas started for tests, with `CANVAS_HEADLESS` set (`1` or `render`), takes it, and lists it among the requests its
[describe](#describe) answers. A canvas with a window refuses it, as the person's input is the person's. No command of
the command line sends it: a test sends it with the command line's library.

The canvas draws the session's board's page off screen as the window would show it, at `size` (16 to 4,096 pixels a
side; 1280x800 when not given), at 1 pixel per point in the dark theme, and feeds it `input`, each step in turn, as
the person's pointer and keyboard would reach it. What the steps change goes to the board's values as the person's
changes go: no revision, no mark on the tab. The answer is the board's values after the last step, as
[state_get](#state_get) gives them. The page keeps what has the keyboard focus from one call to the next, until the
board goes, so that text typed in one call goes into the field a click in the call before chose, and how far each
scrolling region is scrolled.

| Step | What it does |
| --- | --- |
| `{"click": "<item>"}` | Presses the primary button at the centre of the item's control, of a sound's button, which plays or stops it and allows sound on the board ([Sound](#sound)), or of an item with a `do`, which runs as it is clicked ([Actions](#actions)), and lets it go there; with `"at": [0.25, 0.5]`, at that spot, two fractions of the control's width and height from its top left corner. Of an image with a `do`, the spot is one of the image as it is drawn, without its title and caption, so that a test aims at a pixel, at its centre, at any scale: `[0, 0]` is the top left pixel, `[1, 1]` the bottom right one, and the `send` the click records carries the pixel in `point` ([Events](#events)). Of a drawing, the spot is one of the drawing as it is drawn, half a point inside its edges, and the `send` the click records carries it in the drawing's units in `point`, and the shape it falls on in `shape` ([Drawings](#drawings)). Since 0.1.0, of a scene with a `do`, the spot is one of the view, and the click picks a point of the scene as the person's does, which the `send` carries ([3D views](#3d-views)): on a canvas started with `CANVAS_HEADLESS=render` alone, as only that one draws scenes, and once the page's view of the scene is built. A click before then is `bad_request` before the pointer moves, after the steps before it ran: run it again in a moment. A click into a field gives it the keyboard focus. |
| `{"click": "<item>", "link": "<name>"}` | Clicks a styled text's link, as the person would: at the middle of the first character in sight of the spans that name it, which runs the link's actions in place of the item's `do` ([Styled text and code](#styled-text-and-code)). It takes no `at`. Since 0.1.0. |
| `{"drag": "<item>", "from": [0.5, 0.5], "to": [0.9, 0.5]}` | Presses at the spot `from` of the item's control, moves to `to` with the button held, and lets go there. On a scene it orbits the camera as the person's drag does, and with `"shift": true` pans it; a camera field that names a value of the state sets it. Since 0.1.0 (canvas #56), a drag without `shift` that starts on a node with `drag`, or on what it holds, moves the node in place of the camera, writing the values of its `move` as the person's does ([3D views](#3d-views)). A `drag` on a scene whose `orbit` is `false` is `bad_request`. |
| `{"type": "<text>"}` | Types the text into what has the keyboard focus. |
| `{"key": "<name>"}` | Presses the key and lets it go, with `"ctrl": true` or `"shift": true` held down: a key as egui names it, such as `Enter`, `Tab`, `Backspace`, `ArrowLeft` or `A`, or as a board binds it, such as `Num1` ([Actions](#actions)). A key the board binds runs its actions unless a field has the keyboard. Since 0.1.0 the canvas's own keys do as they do in the window, and none of the three runs a binding: `F5` brings the step's board to the front and into the full view, or ends the full view when it shows that board; `Escape` leaves the full view that shows that board, when no field has the keyboard, as a board's `Escape` runs in the normal view; and `F6`, which opens the window's panel of notes, does nothing, as the stand-in's page has none ([board_show](#board_show)). `V` with `ctrl`, the canvas's own since 0.1.0 (canvas #81), runs no binding and hands nothing over: a stand-in hands a content over with a `hand` step. Since 0.1.0 (canvas #97), with `"hold": true` the step presses the key and keeps it down on the stand-in's page of the board, where a `held` of the board reads it ([Held keys](#held-keys)), through the steps after it and after the call, until a step lets it go with `"hold": false`. The press runs the key's binding once, as any press does. A `hold` takes neither `ctrl` nor `shift`, and a key a `held` cannot ask about, `Tab`, `F5`, `F6` or a modifier key, is `bad_request` with it. While a key is held so, a `key` step that presses it is `bad_request`, as it is down already; a `chat` step, which presses End and Enter itself, lets those two go. |
| `{"note": "<text>", "on": "<item>", "at": [0.25, 0.5]}` | Writes a note as the person writes one in the window's panel of notes, by `stand_in`, which records its `note` event ([Notes](#notes)): on the board, or with `on` on that item, or with `at` as well at the pixel of the image `on` names that the spot falls on, two fractions of the image as it is drawn, read as a `click`'s `at`, whether the image has a `do` or not. While the image's picture is not there yet, the note is on the image. On a scene, `at` is a spot of the view, and the note is at the point of the scene the ray through it hits, in the space of the innermost node with an `id` round the surface hit, with `at` and `node`, as the person's pick of a spot in the panel puts it ([3D views](#3d-views)), and on the scene as a whole where the ray hits nothing; as for a `click` on a scene, once the page's view of the scene is built, and `bad_request` before then. Since 0.1.0. |
| `{"rate": "helpful"}` | Rates the board as the person rates it with the pair in the window's tab bar ([Notes](#notes)), `helpful` or `not_helpful`, at its latest revision, by `stand_in`: the same pick as the last one at that revision records nothing, and any other records a `rating` event ([Events](#events)). Since 0.1.0. |
| `{"chat": "<item>", "text": "<words>"}` | Sends a line in the field of a feed with `chat`, as the person sends one: clicks into the field, types the words at its end and presses Enter, by `stand_in`, which makes the feed's entry and records a `chat` event ([Chat](#chat)). A line that is blank once trimmed is not sent, as the field sends none. Since 0.1.0. |
| `{"allow": "sound"}` | Presses the board's "Allow sound here", as the person presses it, which allows sound on the board until the canvas ends ([Sound](#sound)). The board shows it under its title once a sound of it was refused, until sound is allowed there: a step while it shows none, or while it is out of sight, is `bad_request` as it runs. A canvas started for tests plays its sounds silently. Since 0.1.0. |
| `{"hand": "<hash>", "what": "image", "on": "<item>"}` | Hands over, as the person would, a content the store holds already, put with [content_put](#content_put) ([Content from the person](#content-from-the-person)): `what` is `text`, `image` or `file`, and a file takes its `name` as well, 1 to 255 bytes without a `/`, which a text and a picture take none of. It records a `handed` event by `stand_in`, a text and a picture with `how` `paste` and a file with `drop`, with `on`, when given, as the item the pointer was over. The canvas reads neither a clipboard nor a file for it, and the page takes no input from it. Since 0.1.0 (canvas #81). |
| `{"scroll": "<item>", "by": [0, 400]}` | Turns the mouse wheel with the pointer over the item, any item the board draws, at the centre of the part of it in sight, which moves the scrolling region under the pointer, or the board when it scrolls as a whole ([Layouts](#layouts)), by `by`: `[dx, dy]` in points, each from -100,000 to 100,000, a positive `dy` bringing what is further down into sight, as far as the region goes. Every region scrolls up and down only, so `dx` moves nothing yet: it is kept for regions that scroll sideways. Over a scene, at the centre of its view, it zooms the camera instead, a positive `dy` farther away, as the wheel turned toward the person, with `"ctrl": true`, or once a step pressed on the scene, until the pointer leaves it, as the person's wheel does ([3D views](#3d-views)). Since 0.1.0. |

A call is checked before any step runs: a step that does not read is `bad_request`, as any call that does not read is,
and so is a `note` step with `at` and no `on`, or a `rate` step that gives neither `helpful` nor `not_helpful`; more
than 100 steps are `too_large`; a `size` out of range is `bad_content`; a `note` step's text is checked as
[note_add](#note_add) checks one, blank `bad_content` and past 4,096 bytes `too_large`; a `chat` step's words past 4,096
bytes are `too_large`; a `hand` step of a file without a `name`, of a text or a picture with one, or with a `name` that
is empty, past 255 bytes or holds a `/`, is `bad_request`; a step that names an item the board does not have is
`no_such_item`, a `note` step's `at` on an
item that is neither an image nor a scene `bad_content`, a `note` step that would take the board past 200 notes `too_large`, and a `click`
that names an item that is no control or sound and has no `do`, a `drag` that names an item that is no control, a
`click` with `link` on an item that is no styled text, of a link the item lacks, or of a link no span in sight names, a
key egui does not name, or a `chat` step on an item that is no feed or on a feed without `chat`, `bad_request`. So is a
step before the first `scroll` step that aims at a control or an item out of sight on the page, below its bottom or
outside the scrolling region it is in, with a `size` that reaches it in the hint, and a first step that aims at one the
page does not draw: on a page of a `pages` node that does not show, or hidden by a live `shown` ([Live
properties](#live-properties)). A later step at one the page does not draw is checked as it runs, as a step before it
can show it: a press that turns the page, a toggle that a `shown` reads. A step can still move a later step's control
out of sight, as text typed into a field of several lines grows the field, and a `scroll` step moves what the steps
after it aim at, which are checked as they run, a `note` step's `at` as a `click`'s spot: such a step out of sight, or
not drawn, fails the call, `bad_request` as well, after the steps before it ran, and what they changed stays; the
message names the step, as `input[2]`, and says so. A `click` or a `drag` whose spot is covered by what is drawn over
its control, as a node of `layers` drawn after it, which a press there would reach in its place, fails the call in the
same way, before the press, so that nothing is pressed: aim at a spot of the control that nothing covers, with `at`, or
change the layout. A `hand` step of a hash the store does not hold fails the call as it runs too, `no_such_content`,
with its step named. A scroll to the end of a feed and a press of the button there, and a picture handed over on an
item:

```json
{"protocol": 1, "session": "s1", "request": {"command": "stand_in", "board": "feed", "input": [{"scroll": "post1", "by": [0, 100000]}, {"click": "more"}]}}
{"ok": true, "result": {"board": "feed", "state": {"more": 1}}}
{"protocol": 1, "session": "s1", "request": {"command": "stand_in", "board": "song", "input": [{"click": "play"}, {"click": "tempo", "at": [0.75, 0.5]}, {"click": "notes"}, {"type": "a note"}]}}
{"ok": true, "result": {"board": "song", "state": {"bpm": 160, "notes": "a note", "plays": 1}}}
{"protocol": 1, "session": "s1", "request": {"command": "stand_in", "board": "review", "input": [{"hand": "b3c1f6e2a9d04c7e8f1a2b3c4d5e6f70", "what": "image", "on": "after"}]}}
{"ok": true, "result": {"board": "review", "state": {"picked": "after"}}}
{"protocol": 1, "session": "s1", "request": {"command": "stand_in", "board": "song", "input": [{"click": "play"}]}}
{"ok": false, "error": {"code": "bad_request", "message": "only a canvas started for tests takes stand-in input, as the person's input is the person's, and this canvas has a window", "hint": "start a canvas for tests, with CANVAS_HEADLESS=1 or CANVAS_HEADLESS=render and a socket of its own in CANVAS_SOCKET, and send it there"}}
```

## Failures, by example

A request that needs a session, without one:

```json
{"protocol": 1, "request": {"command": "board_get", "board": "plan"}}
{"ok": false, "error": {"code": "session_required", "message": "`board_get` needs a session, and the request names none", "hint": "pass --session with a name for this agent session, or set CANVAS_SESSION"}}
```

A board the session does not have:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_show", "board": "plans"}}
{"ok": false, "error": {"code": "no_such_board", "message": "the session has no board `plans`", "hint": "run `canvas board list` for the session's boards"}}
```

An item that names a content the store lacks:

```json
{"protocol": 1, "session": "s1", "request": {"command": "item_put", "board": "plan", "item": {"id": "after", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}}}
{"ok": false, "error": {"code": "no_such_content", "message": "the canvas's store has no content `0e7d91c4b2f35a6819e2d3c4b5a69788`", "hint": "put it first: `canvas content put` keeps a content and prints its hash, and `canvas content has` says which hashes the store lacks"}}
```

A whole board with two problems, an item that names a content the store lacks and a layout that names an item the
call does not have, both in one answer:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "compare", "items": [{"id": "intro", "content": {"kind": "markdown", "markdown": "Two ways to go."}}, {"id": "after", "content": {"kind": "image", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}}], "layout": {"row": [{"item": "before"}, {"item": "after"}]}}}
{"ok": false, "error": {"code": "bad_document", "message": "the document has 2 problems, and nothing was changed; the first: items[1]: the canvas's store has no content `0e7d91c4b2f35a6819e2d3c4b5a69788`", "hint": "`problems` lists each, with where it is in the document (`at`), and what to do about it: fix them all, and send the document again", "problems": [{"at": "items[1]", "item": "after", "code": "no_such_content", "message": "the canvas's store has no content `0e7d91c4b2f35a6819e2d3c4b5a69788`", "hint": "put it first: `canvas content put` keeps a content and prints its hash, and `canvas content has` says which hashes the store lacks"}, {"at": "layout", "code": "bad_layout", "message": "the layout names the item `before`, which the document does not have", "hint": "add that item to the document's items, or leave it out of the layout"}]}}
```

Values with two problems, a value of another type than its name's and a name the board does not declare, both in
one answer:

```json
{"protocol": 1, "session": "s1", "request": {"command": "state_set", "board": "song", "values": {"bpm": "fast", "tempo": 120}}}
{"ok": false, "error": {"code": "bad_document", "message": "the call has 2 problems, and nothing was changed; the first: values.bpm: `bpm` is a number, and this value is text", "hint": "`problems` lists each, with where it is in the call (`at`), and what to do about it: fix them all, and send the call again", "problems": [{"at": "values.bpm", "code": "bad_document", "message": "`bpm` is a number, and this value is text", "hint": "set `bpm` to a number: a name keeps the type of the starting value its document declares, and a document that declares it with another starting value changes its type"}, {"at": "values.tempo", "code": "no_such_state", "message": "board `song` declares no `tempo` in its state", "hint": "declare it in the document's `state`, with its starting value, by `canvas board apply` or a patch's `state` change; `canvas state get song` lists the names the board declares"}]}}
```

A patch with two problems, a `set` of an item the board does not have and a layout that names it, both in one
answer:

```json
{"protocol": 1, "session": "s1", "request": {"command": "board_patch", "board": "compare", "changes": [{"set": {"item": "legend", "caption": "Read left to right"}}, {"layout": {"row": [{"item": "before"}, {"item": "legend"}]}}]}}
{"ok": false, "error": {"code": "bad_document", "message": "the patch has 2 problems, and nothing was changed; the first: changes[0]: board `compare` has no item `legend`", "hint": "`problems` lists each, with where it is in the patch (`at`), and what to do about it: fix them all, and send the patch again", "problems": [{"at": "changes[0]", "item": "legend", "code": "no_such_item", "message": "board `compare` has no item `legend`", "hint": "put it on the board first, before this change in a patch or with `canvas item put`; `canvas board get compare` lists the board's items"}, {"at": "changes[1]", "code": "bad_layout", "message": "the layout names the item `legend`, which board `compare` does not have", "hint": "put that item on the board first, or leave it out of the layout; `canvas board get compare` lists the board's items"}]}}
```
