# Helpers

Read the [quick start](README.md) first.

A board does what its document describes in the frame the person acts, and your turn takes seconds. Logic between the
two, such as checking an answer, choosing the next question or following a file, goes into a helper: a process of yours
that holds a `canvas watch` and answers its board's events with `state set` and `board patch`, in milliseconds
([../plan.md](../plan.md), "How fast each thing reacts").

`canvas guitar quiz` is the kit's helper. Start it in the background, as you would a watcher: `canvas guitar quiz chords
G C D Em Am &`. It writes its board, brings it to the front, prints its first line, which is the kit's answer, and keeps
running. That line holds `session`, the session it works in, `pid`, its process, and `seed`, which asks the same
questions again with `--seed`. As each round ends it prints a line with the score, what was missed and how fast it
answered. Its last line, as it ends, holds the whole quiz: read it then, and talk the result over with the person. It
ends when the person presses Done, after `--idle` minutes without an answer (30), or within 10 seconds of its board
being removed, which is how you end it and still get its last line: `canvas board remove chords --session <its
session>`. A canvas that ends ends it with that failure as its last line, and a process you end with a signal prints
none.

A helper works in a session of its own: the quiz in yours with `-quiz` after it. So your own watcher never wakes for its
board, and the board's subtitle says whether the helper listens, not whether you do. When a helper has gone, the
subtitle says "... is not listening, last looked ...", with how many of the person's sends wait, and what the person
used keeps its ring: sent, never read. Read its board with its session: `canvas snapshot chords --session <its session>
--out quiz.png`. A second quiz on the same session is refused while one runs.

A helper of your own follows the same pattern. This one rolls two dice when the person presses Roll, and says what
they came to. A board can draw a number by itself, with `random` ([time.md](time.md), "A board that plays by itself"),
and a helper is for what a board cannot hold: a file to follow, a program to ask, a rule too long for expressions:

```python
#!/usr/bin/env python3
"""A helper: rolls two dice each time the person presses Roll on the board `dice`."""
import json, os, random, signal, subprocess, sys

env = dict(os.environ, CANVAS_SESSION=os.environ["CANVAS_SESSION"] + "-dice")  # a session of its own

def canvas(*words, given=None):
    """One `canvas` command in the helper's session, and its answer."""
    done = subprocess.run(["canvas", *words], input=given, capture_output=True, text=True, env=env)
    return json.loads(done.stdout)

# From the session's newest event on, so that no older one is answered.
mine = [s for s in canvas("status")["result"]["listening"] if s["session"] == env["CANVAS_SESSION"]]
since = mine[0]["newest"] if mine else 0
board = {
    "title": "Dice",
    "state": {"said": "Press Roll."},
    "items": [
        {"id": "roll", "content": {"kind": "button", "label": "Roll"}, "do": [{"send": "roll"}]},
        {"id": "dice", "content": {"kind": "text", "text": "Press Roll."}, "live": {"text": {"value": "said"}}},
    ],
}
canvas("board", "apply", "dice", "--stdin", "--show", given=json.dumps(board))
watch = subprocess.Popen(["canvas", "watch", "--since", str(since)], stdout=subprocess.PIPE, text=True, env=env)
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))  # ended, it ends its watch too: no event is read for nothing
try:
    for line in watch.stdout:  # the watch's answer first, then one event a line
        event = json.loads(line)
        if event.get("board") == "dice" and event.get("kind") == "send" and event["payload"]["what"] == "roll":
            a, b = random.randint(1, 6), random.randint(1, 6)
            canvas("state", "set", "dice", "--stdin", given=json.dumps({"said": f"{a} and {b}: {a + b}"}))
finally:
    watch.terminate()
```

It ends when the canvas ends, or when you end its process, and its watch with it, so that no press is read with nobody
to answer it. Each answer of a script costs a command line's start; the quiz, a program that holds its watch and calls
the canvas itself, has its mark for an answer in the canvas 3 to 5 ms after the press at the median (#54), where a press
reaches a watcher's line in about 1.4 ms (#47).
