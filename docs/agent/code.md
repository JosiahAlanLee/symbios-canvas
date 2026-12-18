# Code and diffs

Read the [quick start](README.md) first.

`canvas code src/lib.rs --lines 120-160 --mark 131 --mark 140-142` shows lines 120 to 160 of a file on the board
`code`. The lines are numbered as in the file and coloured by its extension, the marked ones are tinted with a bar at
their edge, and the board's tab comes to the front. `canvas diff before/lib.rs src/lib.rs` shows what changed between
two files on the board `diff`: removed lines on red with `-`, added lines on green with `+`, the old and the new line
number beside each, and three lines round each change (`--context N`). Both take `--board`, `--title`, `--snapshot`
and `--session` as `show` does, and their answers name the item, for a patch after. They colour Rust in full, and
strings, numbers and comments in some other languages (`canvas help code` lists them); any other file shows numbered
and uncoloured. The canvas knows no languages: the colours are the command's, written as spans.

A mark from the command line has no words, as the words a person sees come from a file. To say why a line is marked,
put a `code` item in a document yourself, whose `marks` take a `label` ([../protocol.md](../protocol.md), "Styled text
and code"), or say it where you talk with the person.

**Words in colour.** A `styled` item is text in spans. Each span takes its own `color`, `background`, `strong`,
`italic`, `mono` and `size`, and a `link`, which runs the actions of its item's `links` when the person clicks it:

```json
{"id": "status", "links": {"warnings": [{"send": "warnings"}]}, "content": {"kind": "styled", "spans": [
  {"text": "Build ", "size": 1.4},
  {"text": "passed", "color": "green", "strong": true, "size": 1.4},
  {"text": "\n3 warnings in "},
  {"text": "src/lib.rs", "mono": true},
  {"text": " - "},
  {"text": "show them", "link": "warnings"}
]}}
```

A colour is a name the canvas shades for its theme, so that it stays readable on a dark window and on a light one:
`red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink` or `gray`. A `#rrggbb` is drawn as given, and may
vanish on one of the two. `strong` draws in the theme's strong text colour, as the canvas's font has one weight. A
click on a link reaches you as a `send`, `by` `person`, with the link's name as `link` and its words as `label`.
