# Boards: the whole loop

Making, changing, looking at and watching a board, in full: the [quick start](README.md) has the short way.

## What it is

- One app, `symbios-canvas`: a window on the person's desktop that serves every agent session on the machine. Each
  board is a tab. Closing the window ends the app; the boards stay on disk.
- One command line, `canvas`, which talks to the app over a local socket. Every command prints ONE JSON object,
  `{"ok": true, "result": ...}` or `{"ok": false, "error": {"code": ..., "message": ..., "hint": ...}}`, and exits
  with 0 or 1. Anything meant for a person goes to stderr. An error's `hint` says what to do next.
- Content comes from a file or stdin (`--file F` or `--stdin`), never from an argument alone, so shell quoting
  cannot change what the person sees.
- You choose the ids of your boards and items. Running a command twice leaves the same board: a put on an id that
  is there replaces it.
- The canvas keeps its own copy of every file you show, so a board survives its file changing or going.
- It is quiet: nothing redraws unless something changed, it makes no sound without the person's consent, it never
  asks for the keyboard focus, and it never raises its window over the person's work. The desktop may give it the
  focus once, when it opens, so start it once and leave it running, rather than once per board.

## Setting up

1. Build both binaries, pinned as the repo's `CLAUDE.md` says:
   `cargo build --release --offline -p symbios-canvas -p symbios-canvas-cli`. `canvas start` runs the app binary
   beside its own executable, or the one `CANVAS_APP` names.
2. Name your desk: `export CANVAS_SESSION=<name>`, or `--session` on each command. A session is a lasting desk,
   named by its project or its role, such as `hub` or `guitar`, not one run of your harness: its boards with their
   notes and chats, its events, and how far they were read stay for the next agent session that uses the name. A
   name is 1 to 64 ASCII letters, digits, `-` and `_`. Your session reaches only its own boards.

   To pick a desk up, name it again: `canvas board list` lists its boards, `canvas board get <board>` reads one,
   `canvas note list <board>` gives its notes, and `canvas status` says under `listening` the newest event the desk
   was given, `read`, from which `canvas wait` reads on. Two agents can share a desk, but nothing coordinates them
   yet (#86): the last write to a board wins, unseen by the other, and the person's chat lines reach both, each
   counting as the console. Give each agent a desk of its own unless the person wants them to share one.
3. `canvas start` returns once the canvas answers, with its status and `started`: `true` when this call launched it,
   together with `log`, the file its output goes to (the run before keeps its log beside it, as
   `canvas.previous.log`); `false` when a canvas was already running, which it leaves be, so starting twice is safe.
   `canvas status` reports the canvas's versions, its process id, how long it has run, and its sessions and boards.
   A canvas of another protocol version answers `protocol_mismatch`: `canvas restart` starts the one that came with
   your command line, and the boards stay. A canvas of an older build lacks what came after it, and a call that
   uses that is answered `older_canvas` (below). `canvas stop` returns once the canvas has ended.

## The loop

1. A few files as they are take one command: `canvas show notes.md plot.png` makes the board `show`, or the one
   `--board` names, those files, one item each, of the kind the extension says, such as `.md` and `.markdown`
   Markdown, `.png`, `.jpg` and `.jpeg` an image and `.csv` a table, or else the file's first bytes (an image when it
   starts as one, text when not), with the file's name as its title, and brings its tab to the front. The answer's
   `files` give each item's id, the file's name without its extension, and its kind, for a patch after.
   `canvas help show` lists every extension and how an id is made.

   A 3D model, a GLB or a glTF, shows the same way: `canvas show chair.glb` puts it alone in a `scene` item, a 3D
   view whose camera frames it. In a document, a scene's node names a model by
   its `file`, which the command line checks and sends first, as it does an image's:
   `{"kind": "scene", "nodes": [{"file": "chair.glb"}, {"file": "table.glb", "move": [1.5, 0, 0]}]}`. `canvas content
   put --kind model --file chair.glb` keeps one and answers its hash, for a node's `model`. A `.gltf` whose buffers
   and images are files beside it, as Blender's glTF Separate export writes them, works the same way: the command line
   reads each file from the `.gltf`'s folder or a subfolder and sends it too. It never fetches a URL, and refuses a
   path that is absolute or climbs out with `..`, and a link that leads out of the folder; copy such a file into the
   model's folder, or pack the model into one GLB. One limit of image files: the canvas loads one file once, with the
   colour space and sampler of the texture that asked first, so two textures that use the same image file in other
   ways, such as one as colour and one as a normal map, or with other wrapping, both draw it the first one's way, even
   in two models, as the store keeps equal bytes once. Give each use a file of its own, or pack the model into one
   GLB, whose images load for each texture. A model that requires an extension the canvas does not read (Draco,
   meshopt, KTX2, WebP) or holds an image other than a PNG or a JPEG is refused before it is sent, with what to do.

   For captions, a layout or more, write the whole board as one document, and apply it:
   `canvas board apply plan --file plan.json`. The document is `{"title": ..., "items": [...], "layout": ...}`; each
   item is `{"id": ..., "title": ..., "caption": ..., "content": ...}`, and a content names a file in place of its
   own field, a relative path from where you run the command:

   ```json
   {
     "title": "The plan",
     "items": [
       {"id": "intro", "title": "Two ways to go", "content": {"kind": "markdown", "file": "intro.md"}},
       {"id": "before", "caption": "0.26.1", "content": {"kind": "image", "file": "before.png", "alt": "the old hair"}},
       {"id": "after", "caption": "0.26.2", "content": {"kind": "image", "file": "after.png"}},
       {"id": "times", "content": {"kind": "table", "file": "times.csv"}}
     ],
     "layout": {"column": [{"item": "intro"}, {"row": [{"item": "before"}, {"item": "after"}]}, {"item": "times"}]}
   }
   ```

   The board becomes what the document says, in one revision: an item it does not name is removed, and the board
   is made if the session lacks it. The same document again sends no file and makes no revision, so apply it again
   after every edit. A document with problems changes nothing, and the answer, `bad_document`, lists every problem
   in `problems`, each with its place (`at`, such as `items[2]`): fix them all, then apply again.

   After a small edit, a patch sends only what changed: `canvas board patch plan --file patch.json`. A patch is a
   list of changes, each an object of one key: `put` an item, as a document gives it, `remove` one by its id, `set`
   new words on one, `layout` and `title`, such as `[{"set": {"item": "after", "caption": "0.26.3"}}]`. A `set`
   gives `title`, `caption` and an image's `alt`, `null` to take one away, and leaves the rest of the item be. The
   changes are made in their order, together or not at all, as one revision, and problems are answered as a
   document's are, each at its change (`changes[1]`). Write the change into the document too: the next
   `board apply` makes the board what the document says.

   A board can hold named values, its state: each a number, `true` or `false`, or text. The document declares each
   name with its starting value, such as `"state": {"bpm": 90, "key": "A minor"}`, and the name keeps that type.
   `canvas state set plan bpm=120 "key=C major"` sets values, each word read as its name's type, and
   `canvas state get plan` reads them back; `--file` or `--stdin` takes the values as one JSON object in place of
   words. Values are no revision, and they survive a restart. Applying the document again keeps each value whose
   name it still declares with the same type, and `board apply --reset-state` starts every value again; a patch's
   `state` change declares names, or with `null` takes one away ([../protocol.md](../protocol.md), "State").

   Controls let the person change those values without you: an item of a document or a patch can be a `button`, a
   `toggle`, a `choice`, a `slider`, a `number` or a text `field`, each naming with `value` a name the document's
   `state` declares, of the control's type, such as
   `{"id": "tempo", "content": {"kind": "slider", "label": "Tempo", "value": "bpm", "min": 40, "max": 200}}`.
   The person's change shows at once, makes no revision and survives a restart; read what they set with
   `canvas state get plan`. A button adds 1 to its number at each press, so a count that went up is a press. A
   control travels in the document, never in a file: `item put` takes none. `canvas kinds slider`, or another
   control's name, gives its fields ([../protocol.md](../protocol.md), "Items").

   A board that asks the person something declares the answer in its `state`, and gives them the controls to give
   it with:

   ```json
   {
     "title": "Does the new hair look right?",
     "state": {"verdict": "unsure", "note": ""},
     "items": [
       {"id": "after", "content": {"kind": "image", "file": "after.png"}},
       {"id": "verdict", "content": {"kind": "choice", "label": "Does it look right?", "value": "verdict", "options": [
         {"value": "yes", "label": "Looks right"},
         {"value": "no", "label": "Looks wrong"},
         {"value": "unsure", "label": "Not sure"}
       ]}},
       {"id": "note", "content": {"kind": "field", "label": "What is off, if anything", "value": "note", "lines": 3}}
     ],
     "layout": {"column": [{"item": "after"}, {"row": [{"item": "verdict"}, {"item": "note"}]}]}
   }
   ```

   Once the person says they have answered, `canvas state get hair` reads what they chose and wrote, such as
   `{"note": "the fringe", "verdict": "no"}`. A choice marks the option equal to its value; `state set` may give it a
   value that is none of its options, and then it marks none.
2. What each kind shows: `canvas kinds`; what one is read from, its fields and its limits: `canvas kinds <kind>`,
   such as `canvas kinds markdown`. It asks the running canvas, and lists under `only_command_line_knows` what your
   command line has that the canvas lacks. One item at
   a time works too: `canvas item put plan intro --kind markdown --file intro.md` puts or replaces one, and
   `canvas item remove plan intro` takes one off. A large file you show on several boards travels once:
   `canvas content put --kind image --file fig.png` prints its `hash`, which an item names in place of its file,
   with `item put <board> <item> --kind image --hash <hash>` or `{"kind": "image", "hash": ...}` in a document.
   A picture, a sound, a model and each file beside a model may be up to 256 MiB: the command line sends one past
   16 MiB in parts, and a canvas from before parts is named as too old for it. Every other kind holds at most 16 MiB.
3. The layout is a tree of rows and columns whose leaves name items, such as
   `{"row": [{"item": "before"}, {"item": "after"}]}` for a two-up ([../protocol.md](../protocol.md), "Layouts"). A
   row's nodes share its width by `weight`; a column's take the height their content needs. Items the layout does
   not name follow below it; a document without a layout, or `canvas layout set plan --default`, shows one column.
   An item's `title` shows above it and its `caption` below it, in a quieter colour. An image shows at its own size,
   made smaller to fit its place but never larger, so two pictures side by side show at one size only when they
   have one: make them so before you show them.

   To compare a before and an after, `canvas compare hair before.png after.png --before 0.26.1 --after 0.26.2 --show`
   puts the after over the before in one place, cut at a line: the before shows left of it and the after right of
   it. Both show at one size, the narrower picture's, each with its label at an upper corner, and the person moves
   the line with a slider under them or the arrow keys. The line is the board's value `wipe`, from 0, the left edge,
   to 1, the right one: `canvas state get hair` reads where the person left it, `canvas state set hair wipe=0.3`
   moves it, and `canvas snapshot hair --state wipe=0.3 --out wipe.png` draws it there and moves nothing. A picture
   named by its hash needs `--size <w>x<h>`, as the command line cannot read its size, and both pictures must be at
   least that wide, as the canvas never enlarges one. In a window narrower than the pictures, the canvas narrows
   them, labels and all, so the whole pair, the line and the slider stay in sight. The cut is a live property
   any item has: `clip_left`, `clip_top`, `clip_right` and `clip_bottom`, fractions of the item's box, each a number
   or an expression over the board's values, which a track moves too, so that a deck can wipe a picture in
   ([../protocol.md](../protocol.md), "Live properties"). More than two pictures go in a row, or on pages.
4. Look at what you made before the person does: `canvas snapshot plan --out plan.png`, then read the picture. A
   table cut off or an image shrunk to a stamp is found here. The picture is the window's size and shows the board
   from the top, as the person first sees it; `--item <item>` draws one item alone, and `--size 1280x800` another
   size. It prints the file's `path` and the `revision` it shows, never the picture's bytes. `--snapshot plan.png` on
   `board apply`, `board patch` or `show` takes the picture in the same command as the change: the answer adds
   `snapshot`, which holds what `canvas snapshot` prints. Check its `ok`: a picture can fail where the change did not.

   Where words are enough, ask for them and spare the picture: `canvas look plan` prints, for each item, `at`, where
   it is drawn in the picture's pixels, `seen`, whether the first screen shows `all`, `part` or `none` of it, `cut`,
   what a long content leaves out, and for an image `drawn` beside its file's `pixels`. An item shows the first 500
   rows of a table, fewer of a wide one, and the first 100,000 characters of a text: `"cut": {"rows": [500, 10000]}`
   says that the person sees 500 of 10,000 rows, and the answer of `board apply`, `board patch` and `item put` says
   the same of what it put, without a look. The whole content stays in the store; show less at once, or split it
   over items or pages, when the person should see the rest.
5. Tell the person, where you talk with them, what is on the board and what to look at. `canvas board show plan`
   brings its tab to the front inside the canvas, and `--show` on `board apply` or `board patch` does so in the same
   call as the change. Whether the person is there: `canvas status` answers `window`, `null` for a canvas without
   one. Its `last_input` says when they last used the window, in Unix seconds (compare with `date +%s`): a recent
   one is the best sign. Its `focused` says where their keys go, but the desktop may give a new window the focus once
   as it opens, so with `last_input` `null` it says nothing. Its `front` names the board the window shows, and its
   `visible` is `null` where the desktop does not say, as Wayland does not for a window the person is not in.
6. Watch the person's side. `canvas wait --by person --for 600` waits for the person's next event on any of your
   boards, prints it and ends, or ends after 600 seconds with `events` empty; without `--for` it waits as long as it
   takes, and `--board <board>` waits for one board. It reads on from the newest event your desk was given, and
   prints `next`, from which `--since` reads on. `canvas events --since N --wait 100` reads a page of every event
   after N instead: it ends as soon as one comes, or after the wait with an empty page, and you resume from its
   `next`. The person sees what you have read: an event counts as read once `canvas events` or `canvas watch` gave
   it to you, while `canvas wait`, `canvas ask --wait` and `canvas say --wait` give you only the event or the answer
   they print. Until then, the item the person used shows a small
   ring, and a check for a moment once you have read it, and their chat lines and notes say "sent", then "read".
   Each board's subtitle says whether your session listens: while a `canvas watch` of it is open, while a `--wait`
   call of it waits, and for 10 seconds after it last looked: an answer of `canvas events` or of a `--wait` call, a
   line of a watch, or a watch ending. When it does not, the subtitle says when it last looked, and either way how
   many of the person's sends on the board wait unread. So read your events when you come back to a board, and keep
   a watch open while you work with the person on one. `canvas status` shows each session's `listening`. After
   "read", the subtitle says that you are at work, and on what, once you say so with `canvas working <words>`, until
   your next change ([README.md](README.md), "Waiting for the person").
7. The person keeps your boards too. From a tab's menu they pin a board, step through its history and restore a past
   revision, archive it, or delete it once they say yes. You hear what changes a board: `restored`, with `from`, the
   revision it went back to, and `revision`, the new one that holds it, so read the board again before you patch it;
   `archived`, its tab gone and everything kept; and `removed`, the board gone as `canvas board remove` leaves it. A
   pin is no event, nor is a board the canvas archived for being left unused, which the person may set in the
   "Boards" menu. `canvas board list` marks `pinned` and `archived`; `canvas board show` brings an archived board
   back, and so does `--show` on a change, while a change without it is taken and opens no tab. The canvas keeps a
   board's first revision, its latest and the newest 100 you authored, so an older `--revision` is
   `no_such_revision`; and it deletes a content that nothing names an hour after it was last put, checked or read, so
   name what you put on a board within the hour, or put it again
   ([../protocol.md](../protocol.md), "Keeping boards").

## Picking up a desk

A desk lasts: an agent session that names it later finds its boards, their notes, values and chats, and its event
log, as the last one left them.

1. `export CANVAS_SESSION=<the desk's name>`. Without the name, `canvas board list --all` lists every desk's boards
   with their sessions. `--search "<words>"` keeps the boards that hold each word, case aside, in their names,
   titles, items, notes or texts: `canvas board list --all --search "hair shine"`.
2. Read a board before you change it: `canvas board get <board>` for what it holds, `canvas look <board>` for
   where its items are and what is cut, `canvas snapshot <board> --out <board>.png` for how it looks, `canvas note list <board>` for the person's notes, and `canvas state get <board>`
   for what its controls hold. A board marked `archived` has no tab: `canvas board show <board>` brings it back.
3. Read what the person did while no agent listened: `canvas status` gives your desk's `read`, the last event an agent
   was given, under `listening`, and `canvas events --since <read>` reads the events after it.
4. Go on as the loop above does, with the same board ids: the person sees the boards they know move on. To change a
   board whose document you do not have, `canvas board get <board> --document --out <board>.json` writes it as the
   document `board apply` takes, each content the store holds named by its hash, one key a line: edit the part that
   changes, and apply the file. What `board get` prints without `--document` describes the contents, and does not
   apply. For a change of a few items, `canvas board patch` needs no document at all.

## A canvas older than your command line

The command line grows while the canvas stays up, so your `canvas` is often newer than the canvas that runs. A new
kind, field or request never changes the protocol version, so the canvas still reads every call it knows. One that
uses what the canvas lacks is answered `older_canvas`, with what it lacks and the canvas's own refusal, and every
other command still works:

```json
{"ok": false, "error": {"code": "older_canvas", "message": "the running canvas, build 0.1.0, lacks what this call uses: the kind `chart`; it answered: the canvas could not read the request: unknown variant `chart`, expected one of `text`, `markdown`, `image`, `table` at line 1 column 97", "hint": "`canvas restart` starts the canvas that came with this command line, build 0.2.0, which has all it sends; while boards are in use, a restart is the person's call: ask them first"}}
```

`canvas restart` starts the canvas that came with your command line, and the boards stay, but the person sees the
window close and open again, and it may take their keyboard focus once. **While boards are in use, a restart is the
person's call: ask them first**, and use what the running canvas has meanwhile. Where the canvas's description
shows nothing missing, as for a request's own new field, which a description does not show, or where the canvas is
from before `describe`, the answer says that the canvas is older and may lack what the call uses.

## XY pad

Give a slider a second numeric binding with `y_value`. Both bindings must name distinct numbers.
The two axes share the range and optional step. Drag right to increase X or up to increase Y.
The pad holds its position after release. A single state read returns the pair.

```json
{"title":"XY","state":{"x":50,"y":50},"items":[{"id":"pad","content":{"kind":"slider","value":"x","y_value":"y","min":0,"max":100,"step":0.1}}]}
```
