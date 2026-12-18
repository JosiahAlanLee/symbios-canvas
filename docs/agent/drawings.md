# Drawings

Read the [quick start](README.md) first.

A `draw` item shows shapes you place: a chord box, a circle of fifths, a small diagram, a plan whose parts the person
picks. Write it in units you know, and the canvas scales it: `view`, `[x, y, w, h]`, is the box of your units that is
shown, y growing downward, and `size`, `[w, h]`, the points it is drawn at, at most 2,048 on its longer side and
narrowed to the board, keeping its shape; a view of another shape than its `size` is fitted into it and centred. Put one
with `canvas item put <board> <item> --kind draw --file chord.json`, the file holding `{"view": ..., "size": ...,
"shapes": [...]}`, or carry it in a document as `{"kind": "draw", "view": ..., ...}` or `{"kind": "draw", "file":
"chord.json"}`.

The shapes are `line`, `polyline`, `polygon`, `rect` (with `radius`), `circle`, `arc` (a slice with a `fill`, a band
with `inner` too), `curve`, `text` and `group` (with `move`, `turn` and `scale`). Each takes `stroke`, `stroke_width`,
`fill`, `opacity`, `tip` and `id`, and a group gives its shapes those they leave out. A chord box, shortened:

```json
{"kind": "draw", "view": [0, 0, 100, 130], "size": [200, 260], "shapes": [
  {"text": "C", "at": [50, 12], "size": 18},
  {"line": [15, 30, 85, 30], "stroke_width": 4},
  {"group": [{"line": [15, 30, 15, 118]}, {"line": [29, 30, 29, 118]}], "stroke": "gray"},
  {"group": [{"id": "a3", "circle": [29, 85, 6], "tip": "A string, third fret: C"}], "fill": "blue"}
]}
```

A click on a drawing runs its item's `do`, and the `send` carries `point`, where the press fell in your units, and
`shape`, the `id` of the topmost shape under it that has one. So give an `id` to each thing the person may pick, and
read `shape` in the event; a shape without one counts as the innermost group round it that has one. While the pointer is
over a shape with a `tip`, its words show. A text takes its colour from `fill`, and a group's `fill` reaches the texts
in it: keep labels in a group of their own. A line or a polyline is never filled, so a group's `fill` leaves it in the
theme's text colour unless it or its group gives a `stroke`. Colours are the span colours (see Code and diffs). The
protocol page's "Drawings" has every field, the limits, and the chord box and a circle of fifths in full.

`canvas chart builds --file times.csv --x build --y seconds --y-unit s --show` puts a chart of a table's columns on a
board, the table as CSV with a header row or the JSON of its columns and rows, as a table item reads it: a line chart
when x is numbers, bars when it is words, `--kind scatter` for dots. The kit works out the axes, ticks, grid and legend
and draws them as a drawing's shapes. Each bar and dot has a tip with its values, and a line chart shows every series'
value at the x under the pointer. A click sends `point`, with `point` and `shape`, and the answer's `chart` turns them
into data: `plot` is the plot's `[left, top, width, height]` in the drawing's units, and `x` and `y` each give their
range `[from, to]`, so that x is from + (px - left) / width * (to - from), and y the same from the bottom up; a shape's
id names its row's index and its series, such as `p-3-0`. `canvas chart --write chart.json --file times.csv` writes the
drawing to a file in place of a board, for a board of your own: `{"kind": "draw", "file": "chart.json"}` in a document,
with the `do` its answer gives, `[{"send": "point"}]`, when clicks should reach you.
