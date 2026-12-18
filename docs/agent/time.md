# Time: clocks, tracks and moments

Read the [quick start](README.md) first.

A board keeps time by itself, with you away: a song's beat, a slide show's pace, a timer. Its document declares
`clocks`, each by a name, with a `tempo` in beats a minute (60 when not given, so that it counts seconds), or `{"value":
"bpm"}` so that a slider of `bpm` sets it; a `loop`, `[from, to]` in beats; and `cues`, actions that run as it passes a
beat, `{"at": 4, "do": [...]}`, or every so many beats, `{"every": 1, "do": [...]}`. A clock new to a board stands at 0,
paused. The person plays it with a `transport` item, `{"kind": "transport", "clock": "song"}`: a button, the position
and a slider that seeks. Or a key you bind does, `"keys": {"Space": [{"clock": "song", "transport": "toggle"}]}`, and so
does any action list, with `seek` as well. You move it with `canvas clock song song play`, `pause`, `toggle` or `seek
16`, and `canvas state get` shows where each clock stands. A cue's `send` reaches you as an event `by` `clock`, with the
clock and the cue's beat in `beat`, and marks nothing unread. A clock keeps to the system's clock, not to frames: it keeps
time while the window is covered or minimized, though a cue then runs later after its beat, and the event's `time` says
when.

What should move with the beat is a track: `{"clock": "song", "item": "bars", "shape": "playhead", "property": "move",
"keys": [[0, [0, 0]], [16, [640, 0]]]}` moves a drawing's group with the clock, round its loop, and stands where a
paused clock stands. A track moves an item's live properties (`shown`, `title`, `caption`, `text` and the like), a
layout node's `shown` or a pages node's `page`, or a drawing's shape: its `shown`, `opacity`, `fill`, `stroke` and
`stroke_width`, and a group's `move`, `turn` and `scale`. Two keys at one beat make a jump, and `ease` is `step`,
`linear`, the default, `in`, `out` or `in_out`. A property a track moves takes no live expression. Write what follows
the beat as a track, not as a cue that sets a value: a track's value follows the clock's position alone, so it is right
however the clock got there, after a seek too. `transitions` ease what changes otherwise: `{"node": "words", "property":
"page", "secs": 0.4}` slides a deck's page, and `shown` fades an item or a node in and out.

You cannot watch a board move, so read it from pictures. `canvas snapshot song --out song.png --at song=0 --at song=4
--at song=8` draws the board as it would stand at each moment, side by side, each frame under a band that names it,
without moving the board the person sees; a bare `--at 8` names the board's one clock, and `--state part=1` puts a value
in place in every moment. No cue runs in a moment. The answer's `frames` say where each frame is in the picture. The
protocol page's "Clocks", "Tracks and transitions" and "snapshot" have every field and limit.

To hand the person a movement to keep, `canvas export song --frames 30 --to 10 --out frames --video song.mp4` draws
the board a frame every 1/30 of a second for ten seconds, each a moment of its clock at that time and tempo, to
`frames/frame-00001.png` on, and puts them together as a video with `ffmpeg`, which the machine must have; `--clock`
picks one of several clocks, `--from` the first second, `--item` one item, and `--size` the frames' size. At most
120 frames a second and 3,600 frames. As with moments, no cue runs, and the board the person sees does not move.

A 3D view moves with time too. A track by `item` moves a scene's camera, `yaw`, `pitch`, `distance` and `target`, and
one by `item` and `shape`, a node's `id`, moves the node's `move`, `turn` and `scale`, and a light's `strength` and
`color`. A node's numbers, as the camera's, may name values of the board's state instead, which then move it; a field
that names a value takes no track. A model node plays its own animation on a clock, `"animation": {"name": "Walk",
"clock": "walk"}`, posed at the clock's position, its beats taken as seconds, round the animation's length: the names a
model has are its `animation_names` in `canvas board get`. A node with a `do` of its own runs it in place of the item's
when the person clicks the node, and `"drag": true` with `"move": ["x", "y", "z"]`, three values of the state, lets the
person drag the node across the floor, writing the values as it goes. A flight round a model, on a clock of 60 beats a
minute that loops every 8:

```json
{"clocks": {"flight": {"tempo": 60, "loop": [0, 8]}}, "tracks": [
  {"clock": "flight", "item": "stand", "property": "yaw", "keys": [[0, -180], [8, 180]]},
  {"clock": "flight", "item": "stand", "property": "pitch", "keys": [[0, 15], [4, 45], [8, 15]], "ease": "in_out"}
]}
```

`canvas snapshot plan --at flight=0 --at flight=2 --at flight=4 --at flight=6 --out flight.png` then shows four places
on the path, side by side, and each animated model posed at its moment. A model is picked as it stands at rest, so a
click on a part its animation has carried away picks where the part stood.
