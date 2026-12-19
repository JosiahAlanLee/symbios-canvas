# Scripts in the kit

Read the [quick start](README.md) first.

A script that built a board well, and that you ran a third time, becomes a command: when no command of the canvas has
the name, `canvas <name>` runs the executable `canvas-<name>` from the kit's directory, as git runs `git-<name>`. The
next session then finds it in `canvas help`, with a line that says what it does, and runs it as it runs any command.
This page is for whoever writes such a script.

## Where the kit is

One directory, the first of these that is set:

1. the one `CANVAS_KIT` names, an absolute path;
2. `symbios-canvas/kit` in `XDG_CONFIG_HOME`, when that is an absolute path;
3. `~/.config/symbios-canvas/kit`.

`canvas help` names it, as `kit.dir`, whether or not it is there yet; a `CANVAS_KIT` that is no absolute path is
`kit.problem` there. Never the `PATH`: what runs as a canvas command is what was put into the kit, and the kit is the
person's. No command of the canvas makes a script or changes one: what a command writes is a new file, without the
right to run, in the place of the one that was there. So an agent that reaches the canvas through `canvas mcp` alone
adds no script. With a shell you can: tell the person which script you put there and what it does, as you would for
any file outside the project.

```sh
mkdir -p -m 700 ~/.config/symbios-canvas/kit
install -m 700 dice.py ~/.config/symbios-canvas/kit/canvas-dice
```

## What counts as a script

- A file named `canvas-<name>`, with nothing after the name: no `.py`, no `.sh`. The name is written as an id is, 1 to
  64 ASCII letters, digits, `-` and `_`, starting with a letter or a digit. Other files in the directory are passed over.
- A regular file, or a link to one, that its owner may run (`chmod u+x`). Its first line says what runs it, such as
  `#!/bin/sh` or `#!/usr/bin/env python3`; a file that begins otherwise runs only when it is a program itself.
- Neither the file, nor the kit's directory, nor the directory a link leads into can be written by its group or by
  others (`chmod go-w`): whoever can write one of them chooses what the person's command line runs.
- A built-in command always wins. A script named `board` or `status` never runs, and `canvas help` says so.

A file that has a script's name and breaks one of these rules is not passed over as an unknown command: `canvas <name>`
fails with `bad_script`, which says which rule, and its hint how to mend it.

## What a script is given

- Its words: everything after `canvas <name>`, as written and in order, options included. The command line reads none
  of them, so `--session` and `--help` are yours to read or to refuse. It only refuses, before any command, a word
  that is not UTF-8.
- The environment of the command line, and so the session's: `CANVAS_SESSION` and `CANVAS_SOCKET` as the caller set
  them. A command that the script runs works on the caller's desk without a word about it.
- `CANVAS_CLI`: the path of the command line that runs the script. Call the canvas with it, `"$CANVAS_CLI" board apply
  ...`, so that the script uses the same build whether or not `canvas` is on the `PATH`.
- The standard input of the command line: what was piped in, or under `canvas mcp` the call's `stdin`.
- The standard error of the command line: progress and anything else for a person goes there.

## What a script answers

What holds for a command holds for a script, so that a caller reads one kind of answer whatever ran:

- ONE JSON object on stdout and nothing else: `{"ok": true, "result": ...}`, where the result is any JSON value, or
  `{"ok": false, "error": {"code": "...", "message": "...", "hint": "..."}}`, with all three and a hint that says what
  to do next.
- The exit code 0 with an answer that is ok, and 1 with a failure.
- Up to 16 MiB. A script that wrote a picture or a document answers with the file's path, as the commands do.

The command line reads all the script prints, checks the object and the exit code, and prints the script's own text
on one line, each line's end in it as a space. A script that printed nothing, text that is no answer or that not every
JSON reader takes, two objects, or whose exit code contradicts its answer, makes the command fail with `bad_script`,
which says what the script did. The shortest script that keeps the rules ends with a command of the canvas, whose
answer and exit code become its own:

```sh
#!/bin/sh
# canvas-today: the day's date on the board `today`.
if [ "$1" = "--describe" ]; then
    echo "show the day's date on the board \`today\`: canvas today"
    exit 0
fi
printf '{"title": "Today", "items": [{"id": "day", "content": {"kind": "text", "text": "%s"}}]}' "$(date +%F)" |
    "$CANVAS_CLI" board apply today --stdin --show
```

A code of your own, as `error.code`, is passed on as you wrote it, and so is a key of your own beside the three. Where
one of the canvas's own codes fits, such as `bad_arguments` or `no_such_board`, use that
([../protocol.md](../protocol.md), "Failure codes"): a caller knows them. One key is the canvas's: `error.problems`,
the list a document's failure carries, passes only in that shape.

Two things a script cannot do:

- Answer line by line. The command line prints the one answer when the script has ended. A script that waits for the
  person holds its caller that long, as `canvas wait` does.
- Leave a process behind that keeps its stdout. The command line reads until every holder of the script's stdout has
  let go of it, so a helper started from a script is started with its input and output elsewhere:
  `helper </dev/null >/dev/null 2>&1 &`.

## Its line in `canvas help`

`canvas help` lists the kit after the commands:

```json
{"dir": "/home/me/.config/symbios-canvas/kit",
 "how": "an executable `canvas-<name>` in `dir` runs as `canvas <name>` when no command has the name, ...",
 "scripts": [{"name": "dice", "does": "roll two dice on the board `dice`: canvas dice [--show]"},
             {"name": "status", "problem": "a command of the canvas has the name and runs in its place: ..."}]}
```

`does` is the first line the script prints when its only word is `--describe`. For that word a script prints one line
of what it does and how it is called, does nothing else, and exits with 0, within 2 seconds: every `canvas help` asks
every script, all at once, and ends the ones that take longer. Up to 200 characters of the line are shown, and up to
32 scripts, with `more` counting the rest.

A script whose file does not contain the text `--describe`, in its first MiB, is not run to ask, as it would do its
real work each time someone asked for help. It is listed with that as its `problem`, and still runs as a command.
`canvas help <name>` gives one script: its line, how it is called and its file.

Handle `--describe` before anything else, and never call `canvas help` on the way to it. While a script is asked, it
finds `CANVAS_KIT_ASKED` set, and a command line that it runs then lists the kit without asking any script in turn,
each with that as its `problem`: otherwise every script would ask every script, without end.

## An example

It rolls two dice each time it runs, and shows them on a board of the caller's session. Words such as `--show` are
passed on to `board apply`.

```python
#!/usr/bin/env python3
"""canvas-dice: two dice on the board `dice`, rolled anew each time the command runs."""
import json, os, random, subprocess, sys

words = sys.argv[1:]
if words == ["--describe"]:
    print("roll two dice on the board `dice`: canvas dice [--show]")
    sys.exit(0)

def fail(code, message, hint):
    """A failure of the script's own, as a command prints one."""
    print(json.dumps({"ok": False, "error": {"code": code, "message": message, "hint": hint}}))
    sys.exit(1)

other = [word for word in words if word != "--show"]
if other:
    fail("bad_arguments", f"`canvas dice` takes no `{other[0]}`", "give `--show`, or no word")

a, b = random.randint(1, 6), random.randint(1, 6)
board = {"title": "Dice", "items": [{"id": "dice", "content": {"kind": "text", "text": f"{a} and {b}: {a + b}"}}]}
print(f"rolled {a} and {b}", file=sys.stderr)  # for a person: stderr
done = subprocess.run(
    [os.environ["CANVAS_CLI"], "board", "apply", "dice", "--stdin", *words],
    input=json.dumps(board), stdout=subprocess.PIPE, text=True,
)
sys.stdout.write(done.stdout)  # the command's answer, as it came, is the script's
sys.exit(done.returncode)
```

A script may run another through the command line, `"$CANVAS_CLI" <name>`. Eight deep is the most, so that one which
runs itself ends with `bad_script` and not never.

## Under `canvas mcp`

A script is a command there too: `{"args": ["dice", "--show"]}` on the tool `canvas`, with the call's `stdin` as the
script's input, and `{"args": ["help"]}` lists the kit. `canvas_help` with a script's name gives what `canvas help
<name>` prints, unless a page of the guide has the name, such as `time` or `kit`: it asks the script for its line and
never runs it for more.
