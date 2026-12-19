//! `canvas chart`: a table's columns as a line, bar or scatter chart, one `draw` item on a board (canvas #25).
//!
//! The kit works the chart out and the canvas only draws shapes (#48): the table is read as `canvas item put --kind
//! table` reads one ([`crate::content`]), the numbers are read from its cells here, and the scales, the ticks, the
//! axes, the legend and each mark of the data are written as the shapes of one drawing, whose units are its points.
//! No crate for plots, and nothing new in the protocol or the canvas.
//!
//! What the person reads and points at: each bar and dot has a tip and an id (`b-<row>-<series>`, `p-<row>-<series>`),
//! and every x has an invisible band, `x-<row>`, a rect filled at opacity 0 the plot's height, whose tip gives that x
//! and each series' value there, as the cells write them. The bands lie under the bars, the lines and the dots, so that
//! a bar or a dot is the shape found under the pointer, and the band where none is: a line, which gives neither a tip
//! nor an id, lets the pointer through to its band, and an empty or a short bar is pointed at by its band. Every
//! series' lines lie under every series' dots. The item's `do` sends [`SENDS`], whose `point` the answer's `plot` turns
//! back into data ([`Plot`]).
//!
//! Every text is whole inside the drawing, by the kit's estimate of its width: the plot is laid out once, and then
//! narrowed until the x axis's first and last labels, each centred on its tick, are ([`narrowed`]).
//!
//! Each kind at its limit keeps within the one budget of a document's drawings, 10,000 shapes and 100,000 points, and a
//! line longer than 4,096 points is split into polylines that share their ends
//! (`each_kind_at_its_limit_reads_within_the_budget_of_one_document`).

use std::path::Path;

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{
    Cell, Code, Content, Failure, Id, MAX_DRAW_POINTS, MAX_DRAW_SHAPES, MAX_LABEL_BYTES,
    MAX_SHAPE_POINTS, read_draw,
};

use super::Written;
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT};
use crate::content;
use crate::words::{Takes, Words, id, refused};

/// What `canvas chart` takes.
pub const TAKES: Takes = Takes {
    name: "chart",
    usage: "canvas chart (<board> | --write <path>) (--file <path> | --stdin) [--kind line|bar|scatter] [--x \
            <column>] [--y <column>]... [--x-label <words>] [--y-label <words>] [--x-unit <unit>] [--y-unit <unit>] \
            [--zero] [--size <w>x<h>] [--title <title>] [--show] [--transient] [--snapshot <path>] [--session \
            <session>]",
    arguments: &["[<board>]"],
    values: &[
        "file", "kind", "x", "y", "x-label", "y-label", "x-unit", "y-unit", "size", "title",
        "write", SNAPSHOT, SESSION,
    ],
    flags: &["stdin", "zero", "show", "transient"],
    repeats: &["y"],
};

/// What `canvas chart` does, as `canvas help` says it.
pub const DOES: &str = "write a board of one chart of a table's columns, the item `chart`, a drawing. The table is \
                        read as `item put --kind table` reads one, from --file or stdin: CSV with a header row that \
                        names the columns, or the JSON object of its columns and rows. x is the column --x names, the \
                        first when not given: numeric when every one of its cells is a number, else its cells are \
                        categories, in the rows' order, evenly spaced. The series are the columns --y names, given \
                        once for each, at most 8; when none is named, every other column whose cells are all numbers \
                        or empty. A number is a JSON number or a cell that reads as one (1, -2.5, 1e3; no units, no \
                        commas), at most 1e300 in size; an empty cell is a gap, where a line breaks and no bar or dot \
                        is drawn. Any other cell, and an empty x, is refused at its row, counted from 1 after the \
                        header as the table counts it, with its line of the file for CSV, and at its column. --kind: \
                        line, a polyline a run of values, with a dot at each point of a series of at most 60 and at \
                        each lone value, every series' lines under every series' dots; bar, the series' bars side by \
                        side in each category, from 0, a bar of 0 a line 1 point high at the base; or scatter, a dot \
                        a point, which needs a numeric x; line when not given and x is numeric, bar when x is \
                        categories. A line chart sorts its rows by a numeric x. At most 2000 rows for a line chart, \
                        100 for a bar chart, 5000 points in all for a scatter. The y axis has 5 to 9 ticks at 1, 2 or \
                        5 times a power of ten, with grid lines, 3 when every value is the same; a numeric x axis as \
                        many as its width holds; each axis ends on ticks, and its labels are all plain decimals, or \
                        all such as 2.5e6 when its largest tick is from 1e6 up or under 0.001. A bar chart's y axis \
                        holds 0, and --zero makes a line or scatter chart's hold it too. The plot is narrowed so that \
                        every label is whole inside the drawing, each centred on its tick. --x-label under the x axis \
                        and --y-label above the y axis, each at most 100 characters, the column's name when not given, \
                        followed by --x-unit or --y-unit, at most 40 characters, in parentheses. Series' colours in \
                        order: blue, orange, green, purple, red, teal, pink, yellow; with two or more, a legend at the \
                        top right. Each bar and dot has a tip, its values as the cells write them with their units, \
                        and every x has a band, the plot's height, under the bars, lines and dots, whose tip gives \
                        each series' value there, so that an empty or a short bar is pointed at too; a tip is cut at \
                        4096 bytes. The ids are `b-<row>-<series>` for a bar, `p-<row>-<series>` for a dot and \
                        `x-<row>` for a band, a row by its index, counted from 0 after the header, and a series by its \
                        place among the series, from 0. A click on the chart sends `point`, with `point`, where it \
                        fell in the drawing's units, and `shape`, the id under it. --size <w>x<h>, 320x200 to \
                        2048x2048, 960x540 when not given, is the drawing's size in points and its view. The board \
                        becomes this chart and nothing else, titled --title, or the series' names by x's, such as \
                        \"seconds by build\"; --show brings its tab to the front inside the canvas, and with \
                        --snapshot <path> the board is drawn to that file once it is applied. With --write <path> in \
                        place of a board, the drawing, {\"view\", \"size\", \"shapes\"}, is written to that file and \
                        nothing is applied, so that no session is needed and --show, --snapshot and --session are \
                        refused: for a board of one's own, an item {\"kind\": \"draw\", \"file\": \"<path>\"} in a \
                        document, or `item put --kind draw`. The answer adds `chart`: the item, the kind, the rows, \
                        the title, the series, each its column, colour and points, x, its column, label and unit, and \
                        its range [from, to] with its ticks or its categories, whose range is [-0.5, n - 0.5] so that \
                        a category's index is a number on it, y, its range, ticks, label and unit, `view`, `plot`, the \
                        plot's [left, top, width, height] in the drawing's units, and `sends`; a point [px, py] is x = \
                        from + (px - left) / width * (to - from), and y = from + (top + height - py) / height * (to - \
                        from). With --write, the answer gives `file`, the file's absolute path, and `chart` without \
                        `item` and `sends`, with `do`, [{\"send\": \"point\"}], the actions to give the item so that \
                        its clicks reach the agent. \
                        With --transient, the board's revision is a refresh, not history, as `board apply \
                        --transient` makes it";

/// An example of `canvas chart`, as a shell takes it.
pub const EXAMPLE: &str =
    "canvas chart builds --file times.csv --x build --y seconds --y-unit s --show";

/// The id of the chart's item.
pub const ITEM: &str = "chart";

/// What a click on the chart sends: the `send` event's `what`.
pub const SENDS: &str = "point";

/// The most series a chart draws.
pub const MOST_SERIES: usize = 8;

/// The most rows a line chart draws.
pub const MOST_LINE_ROWS: usize = 2_000;

/// The most rows, categories, a bar chart draws.
pub const MOST_BAR_ROWS: usize = 100;

/// The most points a scatter draws, its series' together.
pub const MOST_SCATTER_POINTS: usize = 5_000;

/// The most values a line's series has for each of them to be drawn as a dot as well.
const MOST_DOTTED: usize = 60;

/// The size of a chart, in points, when `--size` gives none.
const SIZE: [f64; 2] = [960.0, 540.0];

/// The least size `--size` gives, each way.
const LEAST_SIZE: [u32; 2] = [320, 200];

/// The most `--size` gives each way: the most a drawing is drawn at on its longer side.
const MOST_SIDE: u32 = 2_048;

/// The series' colours, in their order: the canvas's names, which it shades for each theme.
const COLOURS: [&str; MOST_SERIES] = [
    "blue", "orange", "green", "purple", "red", "teal", "pink", "yellow",
];

/// The colour of the axes, their ticks and the grid, which the canvas shades for its theme.
const AXIS: &str = "gray";

/// The grid's opacity: the axes' gray, light.
const GRID_OPACITY: f64 = 0.3;

/// The size of the ticks' labels and of the legend's names.
const SMALL: f64 = 12.0;

/// The size of the axes' labels.
const LABEL: f64 = 13.0;

/// A character's width, as a share of its text's size: the kit's estimate, as the guitar charts make it.
const CHARACTER: f64 = 0.62;

/// The most ticks on the y axis that the step is chosen for: a step that gives fewer than [`LEAST_Y_TICKS`] is
/// followed by the next smaller one, which gives at most [`MOST_Y_TICKS`] + 1.
const MOST_Y_TICKS: usize = 8;

/// The least ticks on the y axis, but for an axis of one value.
const LEAST_Y_TICKS: usize = 5;

/// The largest size of a value a chart takes: past it, the ticks of an axis that holds it are past the largest number.
const MOST_VALUE: f64 = 1e300;

/// The most characters of `--x-unit` and `--y-unit`.
const MOST_UNIT_CHARACTERS: usize = 40;

/// The most characters of `--x-label` and `--y-label`.
const MOST_LABEL_CHARACTERS: usize = 100;

/// The least room between a label and the drawing's edge, in points.
const MARGIN: f64 = 4.0;

/// The least room between two ticks of a numeric x axis, in points.
const LEAST_X_ROOM: f64 = 64.0;

/// The most characters a category's label shows before it is cut with an ellipsis.
const MOST_CATEGORY_CHARACTERS: usize = 16;

/// The most characters a name shows in a tip.
const MOST_TIP_CHARACTERS: usize = 40;

/// A dot's radius.
const DOT: f64 = 3.5;

/// A line's width.
const LINE_WIDTH: f64 = 2.0;

/// A scatter's dot's opacity.
const SCATTER_OPACITY: f64 = 0.8;

/// The room left of the y axis's labels, right of the plot and under the x axis's label.
const EDGE: f64 = 10.0;

/// A tick's length, out from its axis.
const TICK: f64 = 5.0;

/// The height of a line of the legend, and of the y axis's label above the plot.
const TOP_LINE: f64 = 18.0;

/// The room under the plot: the ticks, their labels, the x axis's label and the edge.
const BOTTOM: f64 = TICK + 4.0 + SMALL + 8.0 + LABEL + EDGE;

/// A chart's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A polyline a run of values.
    Line,
    /// The series' bars side by side in each category.
    Bar,
    /// A dot a point.
    Scatter,
}

impl Kind {
    /// Its name, as `--kind` takes it and the answer gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Bar => "bar",
            Self::Scatter => "scatter",
        }
    }

    /// The kind `word` names.
    fn read(word: &str) -> Option<Self> {
        [Self::Line, Self::Bar, Self::Scatter]
            .into_iter()
            .find(|kind| kind.name() == word)
    }
}

/// The board `canvas chart` applies: the one its words name first, which it needs unless it writes a file
/// ([`write_file`]).
pub fn board(words: &Words) -> Result<Id, Failure> {
    if words.argument(0).is_empty() {
        return Err(refused(
            &TAKES,
            "`chart` needs <board>, the board to apply, or --write <path>, a file to write the drawing to".to_owned(),
        ));
    }
    id("board", words.argument(0))
}

/// What `canvas chart` writes from its words, with the table they name read in `env`: the board of the chart, the
/// item [`ITEM`], whose clicks send [`SENDS`], titled `--title` or by its series and x; its tab brought to the front
/// with `--show`; and `chart` added to the answer.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let made = make(words, env)?;
    let mut content = made.drawing;
    content["kind"] = json!("draw");
    let item = json!({"id": ITEM, "do": actions(), "content": content});
    Ok(Written {
        document: json!({"title": made.title, "items": [item]}),
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("chart".to_owned(), made.answer)]),
    })
}

/// The chart's item's actions: a click sends [`SENDS`].
fn actions() -> Value {
    json!([{"send": SENDS}])
}

/// With `--write <path>`, the drawing written to that file, `{"view", "size", "shapes"}`, checked as the canvas checks
/// a drawing first, and nothing applied: the answer, `file`, the file's absolute path, and `chart`, as without it but
/// for `item` and `sends`, as there is no item, and with `do`, the actions to give the item one makes of the file for
/// its clicks to reach the agent. `None` without `--write`, for a command that applies its board.
pub fn write_file(words: &Words, env: &Env) -> Option<Result<Value, Failure>> {
    let path = words.value("write")?;
    Some(written_to(path, words, env))
}

/// The drawing written to `path`, as [`write_file`] says.
fn written_to(path: &str, words: &Words, env: &Env) -> Result<Value, Failure> {
    if !words.argument(0).is_empty() {
        return Err(refused(
            &TAKES,
            format!(
                "`--write` applies no board, and was given the board `{}`",
                words.argument(0)
            ),
        ));
    }
    for asked in ["show", SNAPSHOT, SESSION] {
        if words.flag(asked) || words.value(asked).is_some() {
            return Err(refused(
                &TAKES,
                format!(
                    "`--{asked}` is for a board the command applies, and `--write` applies none"
                ),
            ));
        }
    }
    let cannot = |why: String| {
        Failure::new(
            Code::Io,
            format!("cannot write the chart to `{path}`: {why}"),
            "name a file in a directory that is there; a relative path starts in the directory the command runs in",
        )
    };
    let file = std::path::absolute(path).map_err(|error| cannot(error.to_string()))?;
    if path.ends_with(std::path::MAIN_SEPARATOR) || file.is_dir() {
        return Err(cannot("it names a directory".to_owned()));
    }
    if !file.parent().is_some_and(Path::is_dir) {
        return Err(cannot("its directory is not there".to_owned()));
    }
    let made = make(words, env)?;
    let bytes = made.drawing.to_string();
    Content::Draw(read_draw(bytes.as_bytes())?).check()?;
    // To a file beside it first, which then takes its name, as a snapshot is written: a new file, so that one there
    // already is replaced whole and keeps none of its rights, such as the right to run (canvas #80).
    crate::commands::write_whole_as(
        &file,
        bytes.as_bytes(),
        "the chart",
        "name a file in a directory that can be written to; a relative path starts in the directory the command \
         runs in",
    )?;
    let mut chart = made.answer;
    if let Some(fields) = chart.as_object_mut() {
        fields.remove("item");
        fields.remove("sends");
        fields.insert("do".to_owned(), actions());
    }
    Ok(json!({"file": file.to_string_lossy(), "chart": chart}))
}

/// What a chart is made of: the drawing, `{"view", "size", "shapes"}`; the board's title; and the answer's `chart`.
struct Made {
    drawing: Value,
    title: String,
    answer: Value,
}

/// The chart `words` ask for, of the table they name read in `env`.
fn make(words: &Words, env: &Env) -> Result<Made, Failure> {
    // The words first, which cost nothing to check, then the table.
    let asked_kind = words
        .value("kind")
        .map(|word| {
            Kind::read(word).ok_or_else(|| {
                refused(
                    &TAKES,
                    format!("`--kind` is line, bar or scatter, not `{word}`"),
                )
            })
        })
        .transpose()?;
    let size = words.value("size").map(size).transpose()?.unwrap_or(SIZE);
    if let Some(given) = words.value("title")
        && given.len() > MAX_LABEL_BYTES
    {
        return Err(refused(
            &TAKES,
            format!(
                "`--title` holds {} bytes, and one holds at most {MAX_LABEL_BYTES}",
                given.len()
            ),
        ));
    }
    for (name, most, hint) in [
        (
            "x-label",
            MOST_LABEL_CHARACTERS,
            "give a shorter label, and the unit with --x-unit",
        ),
        (
            "y-label",
            MOST_LABEL_CHARACTERS,
            "give a shorter label, and the unit with --y-unit",
        ),
        (
            "x-unit",
            MOST_UNIT_CHARACTERS,
            "give a unit such as s, MB or km/h",
        ),
        (
            "y-unit",
            MOST_UNIT_CHARACTERS,
            "give a unit such as s, MB or km/h",
        ),
    ] {
        if let Some(given) = words.value(name)
            && given.chars().count() > most
        {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "`--{name}` holds {} characters, and one holds at most {most}",
                    given.chars().count()
                ),
                hint,
            ));
        }
    }
    let path = match (words.value("file"), words.flag("stdin")) {
        (Some(_), true) => {
            return Err(refused(
                &TAKES,
                "`chart` reads its table from --file or from stdin with --stdin, and was given both".to_owned(),
            ));
        }
        (None, false) => {
            return Err(refused(
                &TAKES,
                "`chart` needs a table: --file <path>, or --stdin".to_owned(),
            ));
        }
        (path, _) => path,
    };
    let table = content::load_table(path, env)?;
    let data = Data::read(&table.columns, &table.rows, table.lines, words)?;
    let kind = match asked_kind {
        Some(kind) => kind,
        None if data.xs.is_numeric() => Kind::Line,
        None => Kind::Bar,
    };
    data.check(kind)?;
    let labels = Labels {
        x: words
            .value("x-label")
            .map_or_else(|| data.x_column.clone(), str::to_owned),
        y: words.value("y-label").map_or_else(
            || {
                data.series
                    .iter()
                    .map(|series| series.column.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            str::to_owned,
        ),
        x_unit: words.value("x-unit").map(str::to_owned),
        y_unit: words.value("y-unit").map(str::to_owned),
    };
    let zero = words.flag("zero") || kind == Kind::Bar;
    let chart = draw(&data, kind, size, &labels, zero)?;
    let title = words
        .value("title")
        .map_or_else(|| default_title(&data), str::to_owned);
    Ok(Made {
        drawing: json!({
            "view": [0.0, 0.0, size[0], size[1]],
            "size": size,
            "shapes": chart.shapes,
        }),
        answer: json!({
            "item": ITEM,
            "kind": kind.name(),
            "rows": data.rows,
            "title": title,
            "series": data.series.iter().enumerate().map(|(index, series)| json!({
                "column": series.column,
                "colour": COLOURS[index],
                "points": series.values.iter().flatten().count(),
            })).collect::<Vec<_>>(),
            "x": chart.x,
            "y": chart.y,
            "view": [0.0, 0.0, size[0], size[1]],
            "plot": chart.plot.rect(),
            "sends": SENDS,
        }),
        title,
    })
}

/// `--size <w>x<h>`: whole points, from [`LEAST_SIZE`] to [`MOST_SIDE`] each way.
fn size(word: &str) -> Result<[f64; 2], Failure> {
    let read = word.split_once('x').and_then(|(width, height)| {
        let side = |side: &str| {
            (!side.is_empty() && side.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| side.parse::<u32>().ok())
                .flatten()
        };
        Some((side(width)?, side(height)?))
    });
    match read {
        Some((width, height))
            if (LEAST_SIZE[0]..=MOST_SIDE).contains(&width)
                && (LEAST_SIZE[1]..=MOST_SIDE).contains(&height) =>
        {
            Ok([f64::from(width), f64::from(height)])
        }
        Some(_) => Err(refused(
            &TAKES,
            format!(
                "`--size {word}` is out of range: a chart is {}x{} to {MOST_SIDE}x{MOST_SIDE} points",
                LEAST_SIZE[0], LEAST_SIZE[1]
            ),
        )),
        None => Err(refused(
            &TAKES,
            format!("`--size` is a width and a height in points such as 960x540, not `{word}`"),
        )),
    }
}

/// The board's title when `--title` gives none: the series' names by x's, as "seconds by build".
fn default_title(data: &Data) -> String {
    let names: Vec<&str> = data
        .series
        .iter()
        .map(|series| series.column.as_str())
        .collect();
    let joined = match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [before @ .., last] => format!("{} and {last}", before.join(", ")),
    };
    cut_bytes(&format!("{joined} by {}", data.x_column), MAX_LABEL_BYTES)
}

/// The words of an axis's label and unit.
struct Labels {
    x: String,
    y: String,
    x_unit: Option<String>,
    y_unit: Option<String>,
}

/// A table's x and its series, read from its cells.
#[derive(Debug, Clone, PartialEq)]
struct Data {
    /// The x column's name.
    x_column: String,
    /// Its cells.
    xs: Xs,
    /// The series, in their order.
    series: Vec<Series>,
    /// The table's rows.
    rows: usize,
    /// The line of the file each row starts on, for CSV.
    lines: Option<Vec<usize>>,
}

/// The cells of x: numbers, or categories.
#[derive(Debug, Clone, PartialEq)]
enum Xs {
    /// Every cell a number, with each one's words, as a bar chart labels it and a tip says it.
    Numbers(Vec<f64>, Vec<String>),
    /// The cells' words.
    Categories(Vec<String>),
}

impl Xs {
    /// Whether every cell is a number.
    fn is_numeric(&self) -> bool {
        matches!(self, Self::Numbers(..))
    }

    /// The cells' words, as categories.
    fn words(&self) -> &[String] {
        match self {
            Self::Numbers(_, words) | Self::Categories(words) => words,
        }
    }
}

/// A series: its column's name, its value in each row, `None` for a gap, and each value's words, as its cell writes
/// it, which its tips show.
#[derive(Debug, Clone, PartialEq)]
struct Series {
    column: String,
    values: Vec<Option<f64>>,
    words: Vec<String>,
}

impl Data {
    /// x and the series of the table of `columns` and `rows`, as `words` name them, the line of the file each row
    /// starts on in `lines` for CSV: each refused at its row and column, with a hint.
    fn read(
        columns: &[String],
        rows: &[Vec<Cell>],
        lines: Option<Vec<usize>>,
        words: &Words,
    ) -> Result<Self, Failure> {
        if rows.is_empty() {
            return Err(Failure::new(
                Code::BadArguments,
                "the table has no rows: a chart needs one row or more",
                "give a row for each x, under the header that names the columns",
            ));
        }
        let place = |row: usize| Place {
            row,
            line: lines.as_ref().and_then(|lines| lines.get(row).copied()),
        };
        let names = || {
            columns
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let find = |option: &str, name: &str| {
            columns
                .iter()
                .position(|column| column == name)
                .ok_or_else(|| {
                    Failure::new(
                        Code::BadArguments,
                        format!("`--{option} {name}` names no column of the table"),
                        format!("name one of its columns: {}", names()),
                    )
                })
        };
        let x = words.value("x").map_or(Ok(0), |name| find("x", name))?;
        let mut picked = Vec::new();
        for name in words.values("y") {
            let at = find("y", name)?;
            if at == x {
                return Err(Failure::new(
                    Code::BadArguments,
                    format!("`--y {name}` names the x column"),
                    "name another column with --y, or another x with --x",
                ));
            }
            if picked.contains(&at) {
                return Err(refused(&TAKES, format!("`--y {name}` is given twice")));
            }
            picked.push(at);
        }
        let x_column = columns[x].clone();
        for (row, cells) in rows.iter().enumerate() {
            if number(&cells[x]) == Read::Empty {
                return Err(at_cell(
                    place(row),
                    &x_column,
                    "is empty, and each row needs its x",
                    "give the row its x, or leave the row out",
                ));
            }
        }
        if picked.is_empty() {
            picked = (0..columns.len())
                .filter(|at| *at != x)
                .filter(|at| {
                    rows.iter().all(|cells| number(&cells[*at]) != Read::Other)
                        && rows.iter().any(|cells| number(&cells[*at]) != Read::Empty)
                })
                .collect();
            if picked.is_empty() {
                // The first cell that kept a column from being a series, to say where.
                let first = (0..columns.len()).filter(|at| *at != x).find_map(|at| {
                    rows.iter()
                        .position(|cells| number(&cells[at]) == Read::Other)
                        .map(|row| {
                            format!(
                                ": {}, column `{}`, holds {}",
                                place(row),
                                columns[at],
                                shown(&rows[row][at])
                            )
                        })
                });
                return Err(Failure::new(
                    Code::BadArguments,
                    format!(
                        "the table has no column of numbers besides x, `{x_column}`, to draw as a series{}",
                        first.unwrap_or_default()
                    ),
                    format!(
                        "name the series with --y, and leave a cell empty for a gap; the columns are {}; {ROWS}",
                        names()
                    ),
                ));
            }
        }
        if picked.len() > MOST_SERIES {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "the chart would draw {} series, and one draws at most {MOST_SERIES}",
                    picked.len()
                ),
                format!("name at most {MOST_SERIES} with --y"),
            ));
        }
        let mut series: Vec<Series> = picked
            .iter()
            .map(|at| Series {
                column: columns[*at].clone(),
                values: Vec::with_capacity(rows.len()),
                words: Vec::with_capacity(rows.len()),
            })
            .collect();
        for (row, cells) in rows.iter().enumerate() {
            for (series, at) in series.iter_mut().zip(&picked) {
                let value = match number(&cells[*at]) {
                    Read::Number(value) if value.abs() > MOST_VALUE => {
                        return Err(too_large(place(row), &series.column, &cells[*at]));
                    }
                    Read::Number(value) => Some(value),
                    Read::Empty => None,
                    Read::Other => {
                        return Err(at_cell(
                            place(row),
                            &series.column,
                            &format!("holds {}, which is not a number", shown(&cells[*at])),
                            "give a number such as 41, -2.5 or 1e3, without units or commas, or leave the cell \
                             empty for a gap",
                        ));
                    }
                };
                series.values.push(value);
                series.words.push(cell_words(&cells[*at]));
            }
        }
        if let Some(empty) = series
            .iter()
            .find(|series| series.values.iter().all(Option::is_none))
        {
            return Err(Failure::new(
                Code::BadArguments,
                format!("column `{}` holds no number", empty.column),
                "name a column of numbers with --y",
            ));
        }
        let words: Vec<String> = rows.iter().map(|cells| cell_words(&cells[x])).collect();
        let numbers: Option<Vec<f64>> = rows
            .iter()
            .map(|cells| match number(&cells[x]) {
                Read::Number(value) => Some(value),
                _ => None,
            })
            .collect();
        let xs = match numbers {
            Some(numbers) => Xs::Numbers(numbers, words),
            None => Xs::Categories(words),
        };
        Ok(Self {
            x_column,
            xs,
            series,
            rows: rows.len(),
            lines,
        })
    }

    /// Where `row` is, as a refusal says it.
    fn place(&self, row: usize) -> Place {
        Place {
            row,
            line: self
                .lines
                .as_ref()
                .and_then(|lines| lines.get(row).copied()),
        }
    }

    /// Whether the chart of `kind` can be drawn of this data: a scatter needs a numeric x, a numeric x on an axis
    /// keeps to [`MOST_VALUE`], and each kind keeps to its limit of rows or points.
    fn check(&self, kind: Kind) -> Result<(), Failure> {
        if kind == Kind::Scatter
            && let Xs::Categories(words) = &self.xs
        {
            let (row, word) = words
                .iter()
                .enumerate()
                .find(|(_, word)| read_number(word).is_none())
                .map_or((0, ""), |(row, word)| (row, word.as_str()));
            return Err(at_cell(
                self.place(row),
                &self.x_column,
                &format!(
                    "holds `{}`, which is not a number, and a scatter needs a numeric x",
                    cut(word, 40)
                ),
                "give --kind line or bar for categories, or --x a column of numbers",
            ));
        }
        if kind != Kind::Bar
            && let Xs::Numbers(numbers, words) = &self.xs
            && let Some(row) = numbers.iter().position(|x| x.abs() > MOST_VALUE)
        {
            return Err(too_large(
                self.place(row),
                &self.x_column,
                &Cell::Text(words[row].clone()),
            ));
        }
        let points: usize = self
            .series
            .iter()
            .map(|series| series.values.iter().flatten().count())
            .sum();
        let (count, most, what) = match kind {
            Kind::Line => (self.rows, MOST_LINE_ROWS, "rows"),
            Kind::Bar => (self.rows, MOST_BAR_ROWS, "rows"),
            Kind::Scatter => (points, MOST_SCATTER_POINTS, "points"),
        };
        if count > most {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "the table gives {count} {what}, and a {} chart draws at most {most}",
                    kind.name()
                ),
                match kind {
                    Kind::Bar => "give fewer rows, or --kind line for a numeric x",
                    _ => "give fewer rows, such as every n-th, or fewer series with --y",
                },
            ));
        }
        Ok(())
    }
}

/// How a refusal counts rows, as the table's own check counts them.
const ROWS: &str = "rows are counted from 1 after the header, as the table counts them";

/// Where a row is, as a refusal says it: the row, from 0 here and from 1 in its words, as the table's own check
/// counts them, and for CSV the line of the file it starts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    row: usize,
    line: Option<usize>,
}

impl std::fmt::Display for Place {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "row {}", self.row + 1)?;
        if let Some(line) = self.line {
            write!(formatter, ", line {line} of the file")?;
        }
        Ok(())
    }
}

/// The failure for the cell at `place` in `column`, which `says` what is wrong with.
fn at_cell(place: Place, column: &str, says: &str, hint: &str) -> Failure {
    Failure::new(
        Code::BadArguments,
        format!("{place}, column `{column}`: the cell {says}"),
        format!("{hint}; {ROWS}"),
    )
}

/// The failure for the number in `cell`, at `place` in `column`, which is past [`MOST_VALUE`] in size.
fn too_large(place: Place, column: &str, cell: &Cell) -> Failure {
    at_cell(
        place,
        column,
        &format!(
            "holds {}, and a chart takes numbers of at most 1e300 in size",
            shown(cell)
        ),
        "write the column in other units, such as millions or 1e-100 of its unit, so that every value is at most \
         1e300 in size",
    )
}

/// What a cell reads as.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Read {
    /// A number.
    Number(f64),
    /// Nothing: a gap.
    Empty,
    /// Anything else.
    Other,
}

/// What `cell` reads as: a JSON number, or words that read as one ([`read_number`]); empty, or blank words; or else.
fn number(cell: &Cell) -> Read {
    match cell {
        Cell::Empty => Read::Empty,
        Cell::Text(text) if text.trim().is_empty() => Read::Empty,
        Cell::Text(text) => read_number(text).map_or(Read::Other, Read::Number),
        Cell::Number(number) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map_or(Read::Other, Read::Number),
        Cell::Bool(_) => Read::Other,
    }
}

/// `text` as a number, spaces round it passed over: digits with at most one point, a sign before them and an exponent
/// after them, such as 1, -2.5, .5 or 1e3; no units, no commas, and nothing `parse` takes besides, such as `inf`.
fn read_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let digits = mantissa.bytes().filter(u8::is_ascii_digit).count();
    let points = mantissa.bytes().filter(|byte| *byte == b'.').count();
    let mantissa_reads = digits > 0 && points <= 1 && digits + points == mantissa.len();
    let exponent_reads = exponent.is_none_or(|exponent| {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    (mantissa_reads && exponent_reads)
        .then(|| text.parse::<f64>().ok())
        .flatten()
        .filter(|value| value.is_finite())
}

/// A cell's words, as a category and a tip show them: its text trimmed, a JSON number as JSON writes it.
fn cell_words(cell: &Cell) -> String {
    match cell {
        Cell::Empty => String::new(),
        Cell::Bool(value) => value.to_string(),
        Cell::Number(number) => number.to_string(),
        Cell::Text(text) => text.trim().to_owned(),
    }
}

/// A cell as a refusal shows it.
fn shown(cell: &Cell) -> String {
    match cell {
        Cell::Text(text) => format!("`{}`", cut(text, 40)),
        other => format!("`{}`", cell_words(other)),
    }
}

/// `value` rounded to a hundredth, so that a drawing holds no long tails of digits.
fn at(value: f64) -> f64 {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// The estimated width of `text` drawn at `size`: [`CHARACTER`] of its size a character.
fn width(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * CHARACTER * size
}

/// `text` on one line, its control characters as spaces, and cut to `most` characters with an ellipsis.
fn cut(text: &str, most: usize) -> String {
    let line: String = text
        .chars()
        .map(|char| if char.is_control() { ' ' } else { char })
        .collect();
    if line.chars().count() <= most {
        return line;
    }
    let mut kept: String = line.chars().take(most.saturating_sub(1)).collect();
    kept.truncate(kept.trim_end().len());
    kept.push('\u{2026}');
    kept
}

/// `text` cut to at most `most` bytes, at a character's edge.
fn cut_bytes(text: &str, most: usize) -> String {
    let mut end = text.len().min(most);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// `label` with `unit` after it in parentheses, when there is one.
fn with_unit(label: &str, unit: Option<&str>) -> String {
    match unit {
        Some(unit) => format!("{label} ({unit})"),
        None => label.to_owned(),
    }
}

/// A value as a tip says it, its cell's `words`, with ` unit` after them when there is one.
fn value_words(words: &str, unit: Option<&str>) -> String {
    match unit {
        Some(unit) => format!("{words} {unit}"),
        None => words.to_owned(),
    }
}

/// A tick's step: `m` times 10 to the `e`, `m` one of 1, 2 and 5.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Step {
    m: f64,
    e: i32,
}

impl Step {
    /// The `k`th multiple of the step, worked out from whole numbers so that 3 times 0.1 is 0.3.
    fn tick(self, k: f64) -> f64 {
        let whole = k * self.m;
        let value = if self.e >= 0 {
            whole * 10f64.powi(self.e)
        } else {
            whole / 10f64.powi(-self.e)
        };
        if value == 0.0 { 0.0 } else { value }
    }

    /// The step's size.
    fn size(self) -> f64 {
        self.tick(1.0)
    }

    /// The decimals a tick's label needs.
    fn decimals(self) -> usize {
        usize::try_from(-self.e).unwrap_or(0)
    }

    /// The next smaller step: 5 after 10, 2 after 5, 1 after 2.
    fn smaller(self) -> Self {
        if self.m < 1.5 {
            Self {
                m: 5.0,
                e: self.e - 1,
            }
        } else if self.m < 3.0 {
            Self { m: 1.0, e: self.e }
        } else {
            Self { m: 2.0, e: self.e }
        }
    }
}

/// An axis's scale: its ends, each on a tick, the step between the ticks, and the ticks.
#[derive(Debug, Clone, PartialEq)]
struct Scale {
    from: f64,
    to: f64,
    step: Step,
    ticks: Vec<f64>,
}

impl Scale {
    /// The scale of the ticks `first` to `last` times `step`.
    fn of(step: Step, first: f64, last: f64) -> Self {
        let count = (last - first).round().max(1.0) as usize;
        let ticks: Vec<f64> = (0..=count)
            .map(|index| step.tick(first + index as f64))
            .collect();
        Self {
            from: ticks[0],
            to: ticks[count],
            step,
            ticks,
        }
    }

    /// The scale at `step` that holds `low` to `high`, ending on a tick at each end, a value within `slack` of a step
    /// past a tick taken as on it, so that the rounding of a value's last digit adds no step.
    fn over(step: Step, low: f64, high: f64, slack: f64) -> Self {
        let size = step.size();
        let first = (low / size + slack).floor();
        let last = (high / size - slack).ceil().max(first + 1.0);
        Self::of(step, first, last)
    }

    /// Where `value` is along the axis: 0 at its start, 1 at its end.
    fn place(&self, value: f64) -> f64 {
        (value - self.from) / (self.to - self.from)
    }

    /// The ticks' labels, all in one form: with an exponent when the largest tick is from 1e6 up or under 0.001, else
    /// plain decimals ([`tick_label`]).
    fn labels(&self) -> Vec<String> {
        let largest = self.ticks.iter().map(|tick| tick.abs()).fold(0.0, f64::max);
        let exponent = largest > 0.0 && !(1e-3..1e6).contains(&largest);
        self.ticks
            .iter()
            .map(|tick| tick_label(*tick, self.step, exponent))
            .collect()
    }
}

/// Whether `low` and `high` are one value, or differ by too little for their size to tell apart.
fn one_value(low: f64, high: f64) -> bool {
    let span = high - low;
    span <= low.abs().max(high.abs()) * 1e-12 || !span.is_finite()
}

/// The scale of an axis from `low` to `high`: ticks at a step of 1, 2 or 5 times a power of ten, the smallest that
/// gives at most `most` ticks and that `fits` takes, the axis ending on a tick at each end; one step either side of a
/// value alone, or of values that differ by too little for their size to tell apart ([`level`]).
fn scale(low: f64, high: f64, most: usize, fits: impl Fn(&Scale) -> bool) -> Scale {
    if one_value(low, high) {
        return level(low);
    }
    let mut e = ((high - low) / most as f64).log10().floor() as i32 - 1;
    loop {
        for m in [1.0, 2.0, 5.0] {
            let scale = Scale::over(Step { m, e }, low, high, 1e-9);
            let count = scale.ticks.len();
            if count <= most && (count <= 2 || fits(&scale)) {
                return scale;
            }
        }
        e += 1;
    }
}

/// The scale of the y axis from `low` to `high`: [`LEAST_Y_TICKS`] to [`MOST_Y_TICKS`] + 1 ticks, the step [`scale`]
/// takes for at most [`MOST_Y_TICKS`], or the next smaller one when that gives fewer than [`LEAST_Y_TICKS`], as 0 to 15
/// at 5 would; 3 ticks for one value ([`level`]).
fn y_scale(low: f64, high: f64) -> Scale {
    let scale = scale(low, high, MOST_Y_TICKS, |_| true);
    if scale.ticks.len() >= LEAST_Y_TICKS || one_value(low, high) {
        return scale;
    }
    // The slack of the step before it, which is up to 2.5 times as large, so that a value the larger step took as on
    // a tick is on one here too.
    Scale::over(scale.step.smaller(), low, high, 3e-9)
}

/// The scale of an axis of one value, `value`: one step either side of it, the largest step that the value is a
/// multiple of and no larger than it; 1 for 0.
fn level(value: f64) -> Scale {
    if value == 0.0 {
        return Scale::of(Step { m: 1.0, e: 0 }, -1.0, 1.0);
    }
    let top = value.abs().log10().floor() as i32;
    for e in (top - 12..=top).rev() {
        for m in [5.0, 2.0, 1.0] {
            let step = Step { m, e };
            let size = step.size();
            if size > value.abs() {
                continue;
            }
            let k = value / size;
            if (k - k.round()).abs() < 1e-9 * k.abs().max(1.0) {
                return Scale::of(step, k.round() - 1.0, k.round() + 1.0);
            }
        }
    }
    let step = Step {
        m: 1.0,
        e: top - 12,
    };
    let k = value / step.size();
    Scale::of(step, k.floor() - 1.0, k.ceil() + 1.0)
}

/// A tick's label at `step`: with `exponent`, as 2.5e6, with as many decimals as the step needs at that power of ten,
/// and none of them a trailing 0, so 2e6 beside 2.5e6; else plain, with as many decimals as the step needs; 0 as 0.
fn tick_label(value: f64, step: Step, exponent: bool) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if exponent {
        let size = value.abs();
        let mut exponent = size.log10().floor() as i32;
        if size / 10f64.powi(exponent) < 1.0 {
            exponent -= 1;
        }
        let mantissa = |exponent: i32| {
            let decimals = usize::try_from(exponent - step.e).unwrap_or(0);
            let written = format!("{:.*}", decimals, value / 10f64.powi(exponent));
            if written.contains('.') {
                written
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            } else {
                written
            }
        };
        let mut written = mantissa(exponent);
        if written.trim_start_matches('-').starts_with("10") {
            exponent += 1;
            written = mantissa(exponent);
        }
        return format!("{written}e{exponent}");
    }
    format!("{:.*}", step.decimals(), value)
}

/// Where the plot is in the drawing: its left, its top, its width and its height, in the drawing's units, which are
/// its points.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plot {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Plot {
    /// `[left, top, width, height]`, as the answer gives it.
    fn rect(self) -> [f64; 4] {
        [self.left, self.top, self.width, self.height]
    }

    /// Its bottom edge.
    fn bottom(self) -> f64 {
        self.top + self.height
    }

    /// Its right edge.
    fn right(self) -> f64 {
        self.left + self.width
    }

    /// Where `value` is down, on `scale`.
    fn y(self, scale: &Scale, value: f64) -> f64 {
        at(self.bottom() - scale.place(value) * self.height)
    }

    /// Where `value` is across, on `scale`.
    fn x(self, scale: &Scale, value: f64) -> f64 {
        at(self.left + scale.place(value) * self.width)
    }

    /// The middle of the `index`th of `count` categories, across.
    fn middle(self, index: usize, count: usize) -> f64 {
        at(self.left + (index as f64 + 0.5) * self.width / count as f64)
    }
}

/// A chart drawn: its shapes, what the answer says of x and of y, and where the plot is.
struct Chart {
    shapes: Vec<Value>,
    x: Value,
    y: Value,
    plot: Plot,
}

/// The x axis on a plot: a numeric x's scale, or none for categories; and its labelled ticks, each where it is across
/// and its label, from the left.
struct XAxis {
    scale: Option<Scale>,
    labelled: Vec<(f64, String)>,
}

/// The x axis of `data` on `plot`, its cells taken as categories when `categories`: a numeric x's scale with as many
/// ticks as the plot's width holds, each labelled; or the categories, every n-th labelled so that no two labels
/// overlap, by the kit's estimate of a text's width.
fn x_axis(data: &Data, categories: bool, plot: Plot) -> XAxis {
    match &data.xs {
        Xs::Numbers(numbers, _) if !categories => {
            let (low, high) = numbers
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                    (low.min(*value), high.max(*value))
                });
            let most = ((plot.width / LEAST_X_ROOM) as usize + 1).max(2);
            let scale = scale(low, high, most, |scale| {
                let widest = scale
                    .labels()
                    .iter()
                    .map(|label| width(label, SMALL))
                    .fold(0.0, f64::max);
                widest + 12.0 <= plot.width / (scale.ticks.len() - 1) as f64
            });
            let labelled = scale
                .ticks
                .iter()
                .map(|tick| plot.x(&scale, *tick))
                .zip(scale.labels())
                .collect();
            XAxis {
                scale: Some(scale),
                labelled,
            }
        }
        xs => {
            let count = data.rows;
            let shown: Vec<String> = xs
                .words()
                .iter()
                .map(|word| cut(word, MOST_CATEGORY_CHARACTERS))
                .collect();
            let slot = plot.width / count as f64;
            let widest = shown
                .iter()
                .map(|label| width(label, SMALL))
                .fold(0.0, f64::max);
            let every = ((widest + 8.0) / slot).ceil().max(1.0) as usize;
            let labelled = shown
                .into_iter()
                .enumerate()
                .step_by(every)
                .map(|(row, label)| (plot.middle(row, count), label))
                .collect();
            XAxis {
                scale: None,
                labelled,
            }
        }
    }
}

/// `plot` narrowed so that the first and the last labels of `axis`, each centred on its tick, are whole inside a
/// drawing `chart_width` wide, at least [`MARGIN`] from its edges, by the kit's estimate of their widths; `None` when
/// they are already. The axis is to be laid out anew on the narrower plot, whose labels may then ask for more.
fn narrowed(plot: Plot, axis: &XAxis, chart_width: f64) -> Option<Plot> {
    let ((first_x, first), (last_x, last)) = (axis.labelled.first()?, axis.labelled.last()?);
    let over_left = MARGIN + width(first, SMALL) / 2.0 - first_x;
    let over_right = last_x + width(last, SMALL) / 2.0 - (chart_width - MARGIN);
    if over_left <= 0.0 && over_right <= 0.0 {
        return None;
    }
    // Where a label is along the plot, from 0 at its left to 1 at its right: the left edge moved in by d moves the
    // first label by d times (1 - its place), and the right edge moved in by d the last by d times its place.
    let along = |x: f64| ((x - plot.left) / plot.width).clamp(0.0, 1.0);
    let mut left = plot.left;
    let mut right = plot.right();
    if over_left > 0.0 {
        left += over_left / (1.0 - along(*first_x)).max(0.05);
    }
    if over_right > 0.0 {
        right -= over_right / along(*last_x).max(0.05);
    }
    // Rounded to hundredths inwards, so that each narrowing gains.
    let (left, right) = (
        (left * 100.0).ceil() / 100.0,
        (right * 100.0).floor() / 100.0,
    );
    Some(Plot {
        left,
        width: at(right - left),
        ..plot
    })
}

/// The chart of `kind` of `data`, `size` points large, with `labels`; its y axis holding 0 when `zero`. A chart past
/// the shapes or the points of one drawing, as a line chart of many series of lone values between gaps, is refused.
fn draw(
    data: &Data,
    kind: Kind,
    size: [f64; 2],
    labels: &Labels,
    zero: bool,
) -> Result<Chart, Failure> {
    let [chart_width, chart_height] = size;
    let values = data
        .series
        .iter()
        .flat_map(|series| series.values.iter().flatten().copied());
    let (mut low, mut high) = values
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
            (low.min(value), high.max(value))
        });
    if zero {
        (low, high) = (low.min(0.0), high.max(0.0));
    }
    let y_scale = y_scale(low, high);
    let y_labels = y_scale.labels();
    let y_room = y_labels
        .iter()
        .map(|label| width(label, SMALL))
        .fold(0.0, f64::max);
    let left = at((EDGE + y_room + TICK + 4.0).max(40.0));
    let y_label = with_unit(&labels.y, labels.y_unit.as_deref());

    // The legend, at the top right, in rows of entries packed from the right; names cut shorter until it takes at
    // most two rows. The y axis's label goes on its last line when there is room, or on a line of its own under it.
    let mut shapes: Vec<Value> = Vec::new();
    let room = chart_width - 2.0 * EDGE;
    let mut legend: Vec<Vec<(usize, String, f64)>> = Vec::new();
    if data.series.len() > 1 {
        for most in [24, 16, 10, 6, 3] {
            legend.clear();
            let mut row: Vec<(usize, String, f64)> = Vec::new();
            let mut used = 0.0;
            for (index, series) in data.series.iter().enumerate() {
                let name = cut(&series.column, most);
                let entry = 10.0 + 5.0 + width(&name, SMALL) + 14.0;
                if !row.is_empty() && used + entry > room {
                    legend.push(std::mem::take(&mut row));
                    used = 0.0;
                }
                used += entry;
                row.push((index, name, entry));
            }
            legend.push(row);
            if legend.len() <= 2 {
                break;
            }
        }
    }
    let y_label = cut(&y_label, ((room / (CHARACTER * LABEL)) as usize).max(4));
    let last_used: f64 = legend
        .last()
        .map_or(0.0, |row| row.iter().map(|(.., entry)| entry).sum());
    let lines = if legend.is_empty() {
        1
    } else if width(&y_label, LABEL) + 24.0 + last_used <= room {
        legend.len()
    } else {
        legend.len() + 1
    };
    let top = at(8.0 + TOP_LINE * lines as f64 + 6.0);

    // The plot, laid out once and then narrowed until the x axis's first and last labels are whole inside the
    // drawing; the y axis's labels are, right of the edge, and every other text is cut to the room it has.
    let categories = !data.xs.is_numeric() || kind == Kind::Bar;
    let mut plot = Plot {
        left,
        top,
        width: at(chart_width - left - 2.0 * EDGE),
        height: at(chart_height - top - BOTTOM),
    };
    let mut axis = x_axis(data, categories, plot);
    for _ in 0..8 {
        let Some(narrower) = narrowed(plot, &axis, chart_width) else {
            break;
        };
        plot = narrower;
        axis = x_axis(data, categories, plot);
    }
    let count = data.rows;
    // Where each row's x is across.
    let across: Vec<f64> = match (&data.xs, &axis.scale) {
        (Xs::Numbers(numbers, _), Some(x_scale)) => {
            numbers.iter().map(|x| plot.x(x_scale, *x)).collect()
        }
        _ => (0..count).map(|row| plot.middle(row, count)).collect(),
    };

    // The grid, behind everything, at the y ticks; the one at 0 in the axes' own gray when it is inside the plot.
    for tick in &y_scale.ticks {
        let y = plot.y(&y_scale, *tick);
        let mut line = json!({"line": [plot.left, y, plot.right(), y], "stroke": AXIS});
        if *tick != 0.0 || *tick == y_scale.from {
            // Faint, but for the line of 0 above the plot's bottom, from which bars grow down.
            line["opacity"] = json!(GRID_OPACITY);
        }
        shapes.push(line);
    }
    // The axes, their ticks and their labels.
    shapes.push(json!({"line": [plot.left, plot.top, plot.left, plot.bottom()], "stroke": AXIS}));
    shapes.push(
        json!({"line": [plot.left, plot.bottom(), plot.right(), plot.bottom()], "stroke": AXIS}),
    );
    for (tick, label) in y_scale.ticks.iter().zip(&y_labels) {
        let y = plot.y(&y_scale, *tick);
        shapes.push(json!({"line": [at(plot.left - TICK), y, plot.left, y], "stroke": AXIS}));
        shapes.push(json!({
            "text": label, "at": [at(plot.left - TICK - 4.0), y], "size": SMALL, "align": "right"
        }));
    }
    let label_top = at(plot.bottom() + TICK + 4.0);
    for (x, label) in &axis.labelled {
        shapes
            .push(json!({"line": [x, plot.bottom(), x, at(plot.bottom() + TICK)], "stroke": AXIS}));
        shapes.push(json!({"text": label, "at": [x, label_top], "size": SMALL, "valign": "top"}));
    }
    let x_answer = match &axis.scale {
        Some(x_scale) => json!({
            "column": data.x_column, "label": labels.x, "unit": labels.x_unit,
            "range": [x_scale.from, x_scale.to], "ticks": x_scale.ticks,
        }),
        None => json!({
            "column": data.x_column, "label": labels.x, "unit": labels.x_unit,
            "categories": data.xs.words(), "range": [-0.5, count as f64 - 0.5],
        }),
    };
    let x_label = cut(
        &with_unit(&labels.x, labels.x_unit.as_deref()),
        ((plot.width / (CHARACTER * LABEL)) as usize).max(4),
    );
    shapes.push(json!({
        "text": x_label, "at": [at(plot.left + plot.width / 2.0), at(chart_height - EDGE)], "size": LABEL,
        "valign": "bottom"
    }));
    shapes.push(json!({
        "text": y_label, "at": [EDGE, at(top - 6.0)], "size": LABEL, "align": "left", "valign": "bottom"
    }));
    for (line, row) in legend.iter().enumerate() {
        let y = 8.0 + TOP_LINE * (line as f64 + 0.5);
        let mut x = chart_width - EDGE - row.iter().map(|(.., entry)| entry).sum::<f64>();
        for (index, name, entry) in row {
            shapes.push(json!({"rect": [at(x), at(y - 5.0), 10.0, 10.0], "fill": COLOURS[*index]}));
            shapes.push(
                json!({"text": name, "at": [at(x + 15.0), at(y)], "size": SMALL, "align": "left"}),
            );
            x += entry;
        }
    }

    // The data: each value in its cell's words with its unit, x's too when it is numeric; a category's name cut.
    let x_unit = labels.x_unit.as_deref();
    let y_unit = labels.y_unit.as_deref();
    let x_column = cut(&data.x_column, MOST_TIP_CHARACTERS);
    let x_words = |row: usize| {
        let words = &data.xs.words()[row];
        if categories {
            cut(words, MOST_TIP_CHARACTERS)
        } else {
            value_words(words, x_unit)
        }
    };
    let tip = |row: usize, series: &Series| {
        let name = cut(&series.column, MOST_TIP_CHARACTERS);
        let value = value_words(&series.words[row], y_unit);
        let tip = if categories {
            format!("{x_column} {}: {name} {value}", x_words(row))
        } else {
            format!("{name}: x {}, y {value}", x_words(row))
        };
        cut_bytes(&tip, MAX_LABEL_BYTES)
    };
    // A band's tip: x, and each series' value there, a line each.
    let band_tip = |row: usize| {
        let mut lines = vec![format!("{x_column} {}", x_words(row))];
        for series in &data.series {
            let name = cut(&series.column, MOST_TIP_CHARACTERS);
            lines.push(match series.values[row] {
                Some(_) => format!("{name}: {}", value_words(&series.words[row], y_unit)),
                None => format!("{name}: no value"),
            });
        }
        cut_bytes(&lines.join("\n"), MAX_LABEL_BYTES)
    };
    let band = |row: usize, from: f64, to: f64| {
        json!({
            "id": format!("x-{row}"),
            "rect": [from, plot.top, at((to - from).max(0.0)), plot.height],
            "fill": AXIS,
            "opacity": 0.0,
            "tip": band_tip(row),
        })
    };
    match kind {
        Kind::Bar => {
            let slot = plot.width / count as f64;
            // A band over each category's slot, under its bars, so that an empty or a short bar is pointed at too.
            for row in 0..count {
                shapes.push(band(
                    row,
                    at(plot.left + row as f64 * slot),
                    at(plot.left + (row + 1) as f64 * slot),
                ));
            }
            let bar = slot * 0.8 / data.series.len() as f64;
            let zero_at = plot.y(&y_scale, 0.0);
            for (row, x) in across.iter().enumerate() {
                for (index, series) in data.series.iter().enumerate() {
                    let Some(value) = series.values[row] else {
                        continue;
                    };
                    let y = plot.y(&y_scale, value);
                    // A bar shorter than a point, as one of 0, is a line of 1 point at the base, out the way it grows.
                    let (from_y, height) = match (y - zero_at).abs() {
                        height if height >= 1.0 => (y.min(zero_at), height),
                        _ if value > 0.0 => (zero_at - 1.0, 1.0),
                        _ if value < 0.0 => (zero_at, 1.0),
                        _ => (zero_at - 0.5, 1.0),
                    };
                    let from = x - slot * 0.4 + bar * index as f64;
                    let inset = if bar > 3.0 { 0.5 } else { 0.0 };
                    shapes.push(json!({
                        "id": format!("b-{row}-{index}"),
                        "rect": [at(from + inset), at(from_y), at(bar - 2.0 * inset), at(height)],
                        "fill": COLOURS[index],
                        "tip": tip(row, series),
                    }));
                }
            }
        }
        Kind::Scatter => {
            for (index, series) in data.series.iter().enumerate() {
                for (row, value) in series.values.iter().enumerate() {
                    let Some(value) = *value else {
                        continue;
                    };
                    shapes.push(json!({
                        "id": format!("p-{row}-{index}"),
                        "circle": [across[row], plot.y(&y_scale, value), DOT],
                        "fill": COLOURS[index],
                        "opacity": SCATTER_OPACITY,
                        "tip": tip(row, series),
                    }));
                }
            }
        }
        Kind::Line => {
            // The rows in the order of their x: a numeric x sorted, categories as they come.
            let mut order: Vec<usize> = (0..count).collect();
            if let Xs::Numbers(numbers, _) = &data.xs
                && !categories
            {
                order.sort_by(|one, other| numbers[*one].total_cmp(&numbers[*other]));
            }
            // A band for each x, half-way to its neighbours, under the lines and the dots.
            for (place, row) in order.iter().enumerate() {
                let x = across[*row];
                let from = if place == 0 {
                    plot.left
                } else {
                    at((across[order[place - 1]] + x) / 2.0)
                };
                let to = if place + 1 == count {
                    plot.right()
                } else {
                    at((across[order[place + 1]] + x) / 2.0)
                };
                shapes.push(band(*row, from, to));
            }
            // Each series' runs of values between gaps, in the order of x.
            let runs: Vec<Vec<Vec<usize>>> = data
                .series
                .iter()
                .map(|series| {
                    let mut runs: Vec<Vec<usize>> = vec![Vec::new()];
                    for row in &order {
                        match (series.values[*row], runs.last_mut()) {
                            (Some(_), Some(run)) => run.push(*row),
                            (None, Some(run)) if !run.is_empty() => runs.push(Vec::new()),
                            _ => {}
                        }
                    }
                    runs
                })
                .collect();
            let point = |series: &Series, row: usize| {
                [
                    across[row],
                    plot.y(&y_scale, series.values[row].unwrap_or(0.0)),
                ]
            };
            // Every series' lines first, then every series' dots, so that no line covers a dot.
            for (index, (series, runs)) in data.series.iter().zip(&runs).enumerate() {
                for run in runs.iter().filter(|run| run.len() > 1) {
                    let points: Vec<[f64; 2]> = run.iter().map(|row| point(series, *row)).collect();
                    for part in pieces(&points) {
                        shapes.push(json!({"polyline": part, "stroke": COLOURS[index], "stroke_width": LINE_WIDTH}));
                    }
                }
            }
            for (index, (series, runs)) in data.series.iter().zip(&runs).enumerate() {
                let dotted = series.values.iter().flatten().count() <= MOST_DOTTED;
                for run in runs {
                    if !dotted && run.len() != 1 {
                        continue;
                    }
                    for row in run {
                        let [x, y] = point(series, *row);
                        shapes.push(json!({
                            "id": format!("p-{row}-{index}"),
                            "circle": [x, y, DOT],
                            "fill": COLOURS[index],
                            "tip": tip(*row, series),
                        }));
                    }
                }
            }
        }
    }
    let (count, points) = counted(&shapes);
    if count > MAX_DRAW_SHAPES || points > MAX_DRAW_POINTS {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "the chart would take {count} shapes and {points} points, and a drawing holds at most \
                 {MAX_DRAW_SHAPES} shapes and {MAX_DRAW_POINTS} points: each value alone between gaps is a dot of \
                 its own"
            ),
            "give fewer rows or fewer series with --y, or fill the gaps",
        ));
    }
    let y_answer = json!({
        "label": labels.y, "unit": labels.y_unit, "range": [y_scale.from, y_scale.to], "ticks": y_scale.ticks,
    });
    Ok(Chart {
        shapes,
        x: x_answer,
        y: y_answer,
        plot,
    })
}

/// `points` as polylines of at most [`MAX_SHAPE_POINTS`] points each, each after the first starting where the one
/// before it ends, so that they join into one line.
fn pieces(points: &[[f64; 2]]) -> Vec<&[[f64; 2]]> {
    let mut parts = Vec::new();
    let mut start = 0;
    while start + 1 < points.len() {
        let end = (start + MAX_SHAPE_POINTS).min(points.len());
        parts.push(&points[start..end]);
        start = end - 1;
    }
    parts
}

/// The shapes and the points of `shapes`, none of them a group, counted as the protocol counts them: a line 2 points,
/// a polyline its points, any other shape 1.
fn counted(shapes: &[Value]) -> (usize, usize) {
    let points = shapes
        .iter()
        .map(|shape| {
            if shape["line"].is_array() {
                2
            } else {
                shape["polyline"].as_array().map_or(1, Vec::len)
            }
        })
        .sum();
    (shapes.len(), points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;
    use crate::document;

    /// `line` read as `canvas chart` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// What `canvas chart` writes for the table `text`, written in `dir` as `name`, with `more` words; its document
    /// read as `board apply` reads a file's, so that it keeps to every cap of a document.
    fn charted(dir: &TestDir, name: &str, text: &str, more: &[&str]) -> Result<Written, Failure> {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        let mut line = vec!["plot", "--file", path.to_str().unwrap()];
        line.extend(more);
        let written = write(&words(&line), &Env::default())?;
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{more:?}: {read:?}");
        Ok(written)
    }

    /// The failure of `canvas chart` for the table `text` with `more` words, in a directory of its own, as tests run
    /// side by side.
    fn refusal(text: &str, more: &[&str]) -> Failure {
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = TestDir::new(&format!("chart-refused-{made}"));
        charted(&dir, "table.csv", text, more).unwrap_err()
    }

    /// The chart's shapes.
    fn shapes(written: &Written) -> &Vec<Value> {
        written.document["items"][0]["content"]["shapes"]
            .as_array()
            .unwrap()
    }

    /// The chart's shape whose id is `id`.
    fn shape<'a>(written: &'a Written, id: &str) -> &'a Value {
        shapes(written)
            .iter()
            .find(|shape| shape["id"] == id)
            .unwrap_or_else(|| panic!("no shape `{id}`"))
    }

    /// The ids of the chart's shapes, in their order.
    fn ids(written: &Written) -> Vec<&str> {
        shapes(written)
            .iter()
            .filter_map(|shape| shape["id"].as_str())
            .collect()
    }

    /// `[from, to]` of an axis in the answer, and its `plot`.
    fn axis(answer: &Value, which: &str) -> [f64; 2] {
        [0, 1].map(|end| answer[which]["range"][end].as_f64().unwrap())
    }

    /// The answer's plot, `[left, top, width, height]`.
    fn plot(answer: &Value) -> [f64; 4] {
        [0, 1, 2, 3].map(|at| answer["plot"][at].as_f64().unwrap())
    }

    /// The point `[px, py]` of the drawing as data, by the answer's `plot` and its axes' ranges.
    fn data_at(answer: &Value, [px, py]: [f64; 2]) -> [f64; 2] {
        let [left, top, width, height] = plot(answer);
        let ([x_from, x_to], [y_from, y_to]) = (axis(answer, "x"), axis(answer, "y"));
        [
            x_from + (px - left) / width * (x_to - x_from),
            y_from + (top + height - py) / height * (y_to - y_from),
        ]
    }

    /// The y axis's scale of `low` to `high`: its ends, and its ticks' labels.
    fn ticked(low: f64, high: f64) -> ([f64; 2], Vec<String>) {
        let scale = y_scale(low, high);
        assert_eq!(scale.ticks.first(), Some(&scale.from));
        assert_eq!(scale.ticks.last(), Some(&scale.to));
        assert!(scale.from <= low && scale.to >= high, "{scale:?}");
        ([scale.from, scale.to], scale.labels())
    }

    #[test]
    fn ticks_step_by_one_two_or_five_times_a_power_of_ten_and_each_axis_ends_on_one() {
        let labels = |labels: &[&str]| {
            labels
                .iter()
                .map(|label| (*label).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ticked(0.0, 1.0),
            (
                [0.0, 1.0],
                labels(&["0", "0.2", "0.4", "0.6", "0.8", "1.0"])
            )
        );
        assert_eq!(
            ticked(0.003, 0.0071),
            (
                [0.003, 0.008],
                labels(&["0.003", "0.004", "0.005", "0.006", "0.007", "0.008"])
            )
        );
        assert_eq!(
            ticked(-5.0, 123.0),
            ([-50.0, 150.0], labels(&["-50", "0", "50", "100", "150"]))
        );
        assert_eq!(
            ticked(1e6, 5e6),
            ([1e6, 5e6], labels(&["1e6", "2e6", "3e6", "4e6", "5e6"]))
        );
        assert_eq!(
            ticked(-12.0, -3.0),
            (
                [-12.0, -2.0],
                labels(&["-12", "-10", "-8", "-6", "-4", "-2"])
            )
        );
        // The commits' test counts: 702 to 958.
        assert_eq!(
            ticked(702.0, 958.0),
            (
                [700.0, 1000.0],
                labels(&["700", "750", "800", "850", "900", "950", "1000"])
            )
        );
        // A value alone, and values all equal: one step either side, the largest step the value is a multiple of.
        assert_eq!(ticked(7.0, 7.0), ([6.0, 8.0], labels(&["6", "7", "8"])));
        assert_eq!(
            ticked(958.0, 958.0),
            ([956.0, 960.0], labels(&["956", "958", "960"]))
        );
        assert_eq!(ticked(0.0, 0.0), ([-1.0, 1.0], labels(&["-1", "0", "1"])));
        assert_eq!(
            ticked(0.1 + 0.2, 0.1 + 0.2),
            ([0.2, 0.4], labels(&["0.2", "0.3", "0.4"]))
        );
        assert_eq!(
            ticked(-5e6, -5e6),
            ([-1e7, 0.0], labels(&["-1e7", "-5e6", "0"]))
        );
        // Many ranges: each between 5 and 9 ticks, at a step of 1, 2 or 5 times a power of ten, ending on a tick.
        for (low, high) in [
            (0.0, 8.0),
            (0.0, 16.0),
            (0.9, 8.1),
            (0.1, 0.85),
            (-0.37, 0.41),
            (1e-9, 3e-9),
            (12_345.0, 98_765.0),
            (-1e12, 1e12),
            (0.0, 41.0),
            (99.0, 101.0),
        ] {
            let scale = y_scale(low, high);
            assert!(
                (5..=9).contains(&scale.ticks.len()),
                "{low} to {high}: {scale:?}"
            );
            assert!([1.0, 2.0, 5.0].contains(&scale.step.m), "{scale:?}");
            assert!(scale.from <= low && scale.to >= high, "{scale:?}");
            for pair in scale.ticks.windows(2) {
                let step = pair[1] - pair[0];
                assert!(
                    (step - scale.step.size()).abs() <= scale.step.size() * 1e-9,
                    "{scale:?}"
                );
            }
        }
    }

    #[test]
    fn a_tick_label_has_the_decimals_its_step_needs_and_large_and_small_values_an_exponent() {
        for (value, m, e, label) in [
            (0.25, 5.0, -2, "0.25"),
            (5.0, 5.0, 0, "5"),
            (0.5, 5.0, -1, "0.5"),
            (1.0, 5.0, -1, "1.0"),
            (2.5e6, 5.0, 5, "2.5e6"),
            (2e6, 5.0, 5, "2e6"),
            (1e7, 5.0, 6, "1e7"),
            (1e6, 1.0, 6, "1e6"),
            (999_999.0, 1.0, 0, "999999"),
            (5e-4, 1.0, -4, "5e-4"),
            (0.001, 1.0, -4, "0.0010"),
            (-2.5e-5, 5.0, -6, "-2.5e-5"),
            (0.0, 1.0, 0, "0"),
            (-0.0, 1.0, 0, "0"),
        ] {
            let exponent = value != 0.0 && !(1e-3..1e6).contains(&f64::abs(value));
            assert_eq!(tick_label(value, Step { m, e }, exponent), label, "{value}");
        }
    }

    #[test]
    fn a_numeric_x_axis_takes_as_many_ticks_as_its_width_holds() {
        let wide = scale(0.0, 100.0, 14, |scale| {
            let widest = scale
                .labels()
                .iter()
                .map(|label| width(label, SMALL))
                .fold(0.0, f64::max);
            widest + 12.0 <= 860.0 / (scale.ticks.len() - 1) as f64
        });
        assert_eq!(wide.ticks.len(), 11, "{wide:?}");
        let narrow = scale(0.0, 100.0, 4, |_| true);
        assert_eq!(narrow.ticks, [0.0, 50.0, 100.0]);
        // Labels too wide for the room take a larger step.
        let long = scale(1_000_000.5, 1_000_010.5, 14, |scale| {
            let widest = scale
                .labels()
                .iter()
                .map(|label| width(label, SMALL))
                .fold(0.0, f64::max);
            widest + 12.0 <= 300.0 / (scale.ticks.len() - 1) as f64
        });
        assert!(long.ticks.len() <= 4, "{long:?}");
    }

    #[test]
    fn csv_and_json_tables_chart_alike_from_a_file_or_stdin_and_category_x_is_a_bar_chart() {
        let dir = TestDir::new("chart-read");
        let csv = "build,seconds\n0.26.1,48\n0.26.2,41\n";
        let json = r#"{"columns": ["build", "seconds"], "rows": [["0.26.1", 48], ["0.26.2", 41]]}"#;

        let from_csv = charted(&dir, "times.csv", csv, &["--y-unit", "s"]).unwrap();
        let from_json = charted(&dir, "times.json", json, &["--y-unit", "s"]).unwrap();
        let from_stdin = write(
            &words(&["plot", "--stdin", "--y-unit", "s"]),
            &Env::default().with_input(csv.as_bytes()),
        )
        .unwrap();

        assert_eq!(from_csv, from_json);
        assert_eq!(from_csv, from_stdin);
        assert_eq!(
            board(&words(&["plot", "--stdin"])),
            Ok(Id::new("plot").unwrap())
        );
        let answer = &from_csv.adds["chart"];
        assert_eq!(answer["kind"], "bar");
        assert_eq!(answer["rows"], 2);
        assert_eq!(answer["title"], "seconds by build");
        assert_eq!(from_csv.document["title"], "seconds by build");
        assert_eq!(
            answer["series"],
            json!([{"column": "seconds", "colour": "blue", "points": 2}])
        );
        assert_eq!(
            answer["x"],
            json!({
                "column": "build", "label": "build", "unit": null, "categories": ["0.26.1", "0.26.2"],
                "range": [-0.5, 1.5]
            })
        );
        // A bar chart's y axis holds 0.
        assert_eq!(
            answer["y"],
            json!({
                "label": "seconds", "unit": "s", "range": [0.0, 50.0], "ticks": [0.0, 10.0, 20.0, 30.0, 40.0, 50.0]
            })
        );
        assert_eq!(answer["view"], json!([0.0, 0.0, 960.0, 540.0]));
        assert_eq!(answer["sends"], "point");
        let item = &from_csv.document["items"][0];
        assert_eq!(item["id"], "chart");
        assert_eq!(item["do"], json!([{"send": "point"}]));
        assert_eq!(item["content"]["kind"], "draw");
        assert_eq!(item["content"]["view"], json!([0.0, 0.0, 960.0, 540.0]));
        assert_eq!(item["content"]["size"], json!([960.0, 540.0]));
        assert_eq!(ids(&from_csv), ["x-0", "x-1", "b-0-0", "b-1-0"]);
        assert_eq!(
            shape(&from_csv, "b-1-0")["tip"],
            "build 0.26.2: seconds 41 s"
        );
        assert_eq!(shape(&from_csv, "b-0-0")["fill"], "blue");
        // The y axis's label above the plot, with its unit; the x axis's under it.
        let texts: Vec<&str> = shapes(&from_csv)
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();
        for text in ["seconds (s)", "build", "0.26.1", "0.26.2", "0", "50"] {
            assert!(texts.contains(&text), "{text}: {texts:?}");
        }
        assert!(!from_csv.show);
        let shown = charted(&dir, "times.csv", csv, &["--show", "--title", "Builds"]).unwrap();
        assert!(shown.show);
        assert_eq!(shown.document["title"], "Builds");
    }

    #[test]
    fn a_numeric_x_is_a_line_chart_of_its_rows_sorted_by_x_whose_gaps_break_the_line() {
        let dir = TestDir::new("chart-line");
        // Rows out of order, a gap in `b` at x 3, and `note` a column of words, which is no series.
        let csv = "x,a,b,note\n2,20,5,two\n1,10,4,one\n3,30,,three\n4,40,7,four\n5,50,8,five\n";

        let written = charted(&dir, "line.csv", csv, &[]).unwrap();

        let answer = &written.adds["chart"];
        assert_eq!(answer["kind"], "line");
        assert_eq!(answer["title"], "a and b by x");
        assert_eq!(
            answer["series"],
            json!([
                {"column": "a", "colour": "blue", "points": 5},
                {"column": "b", "colour": "orange", "points": 4}
            ])
        );
        assert_eq!(axis(answer, "x"), [1.0, 5.0]);
        assert!(answer["x"]["ticks"].as_array().unwrap().len() >= 5);
        // `a` one line through its five points in the order of x; `b` broken at x 3, its first run of two points,
        // and 4 and 5 after the gap.
        let lines: Vec<(&Value, usize)> = shapes(&written)
            .iter()
            .filter(|shape| shape["polyline"].is_array())
            .map(|shape| {
                (
                    &shape["stroke"],
                    shape["polyline"].as_array().unwrap().len(),
                )
            })
            .collect();
        assert_eq!(
            lines,
            [
                (&json!("blue"), 5),
                (&json!("orange"), 2),
                (&json!("orange"), 2)
            ]
        );
        let first = &shapes(&written)
            .iter()
            .find(|shape| shape["polyline"].is_array())
            .unwrap()["polyline"];
        let xs: Vec<f64> = first
            .as_array()
            .unwrap()
            .iter()
            .map(|point| point[0].as_f64().unwrap())
            .collect();
        assert!(xs.windows(2).all(|pair| pair[0] < pair[1]), "{xs:?}");
        // A dot at each point of a series of at most 60, none for the gap; a band for each x, under them.
        let ids = ids(&written);
        assert!(ids.contains(&"p-1-0") && ids.contains(&"p-3-1") && !ids.contains(&"p-2-1"));
        let bands: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| id.starts_with("x-"))
            .collect();
        assert_eq!(
            bands,
            ["x-1", "x-0", "x-2", "x-3", "x-4"],
            "in the order of x"
        );
        let place = |id: &str| ids.iter().position(|one| *one == id).unwrap();
        assert!(place("x-4") < place("p-0-0"), "the bands under the dots");
        let band = shape(&written, "x-2");
        assert_eq!(band["opacity"], 0.0);
        assert!(band["fill"].is_string());
        assert_eq!(band["tip"], "x 3\na: 30\nb: no value");
        assert_eq!(shape(&written, "p-0-1")["tip"], "b: x 2, y 5");
        // The bands meet half-way between their x, the first from the plot's left and the last to its right.
        let [left, _, width, height] = plot(answer);
        let rect =
            |id: &str| [0, 1, 2, 3].map(|at| shape(&written, id)["rect"][at].as_f64().unwrap());
        assert_eq!(rect("x-1")[0], left);
        let ends: Vec<f64> = bands.iter().map(|id| rect(id)[0] + rect(id)[2]).collect();
        assert!((ends[4] - (left + width)).abs() < 0.02, "{ends:?}");
        for pair in bands.windows(2) {
            assert!((rect(pair[0])[0] + rect(pair[0])[2] - rect(pair[1])[0]).abs() < 0.02);
        }
        assert_eq!(rect("x-0")[3], height);

        // Units in the tips; --zero brings 0 into the y axis.
        let zero = charted(
            &dir,
            "line.csv",
            csv,
            &["--zero", "--x-unit", "h", "--y-unit", "s"],
        )
        .unwrap();
        assert_eq!(axis(&zero.adds["chart"], "y")[0], 0.0);
        assert_eq!(shape(&zero, "p-0-1")["tip"], "b: x 2 h, y 5 s");
        assert_eq!(shape(&zero, "x-0")["tip"], "x 2 h\na: 20 s\nb: 5 s");
        assert_eq!(
            axis(answer, "y"),
            [0.0, 50.0],
            "1 to 50 holds 0 at its step of 10"
        );
    }

    #[test]
    fn a_scatter_dots_each_point_translucent_and_a_bar_chart_of_a_numeric_x_labels_its_numbers() {
        let dir = TestDir::new("chart-kinds");
        let csv = "load,seconds,other\n3.1,12.5,1\n1,2,\n2,-4,3\n";

        let scatter = charted(
            &dir,
            "s.csv",
            csv,
            &["--kind", "scatter", "--y", "seconds", "--y-unit", "s"],
        )
        .unwrap();
        let bars = charted(&dir, "s.csv", csv, &["--kind", "bar"]).unwrap();

        assert_eq!(ids(&scatter), ["p-0-0", "p-1-0", "p-2-0"]);
        let dot = shape(&scatter, "p-0-0");
        assert_eq!(dot["tip"], "seconds: x 3.1, y 12.5 s");
        assert_eq!(
            (&dot["opacity"], &dot["circle"][2]),
            (&json!(0.8), &json!(3.5))
        );
        assert_eq!(scatter.adds["chart"]["title"], "seconds by load");
        assert_eq!(
            bars.adds["chart"]["x"]["categories"],
            json!(["3.1", "1", "2"])
        );
        // A bar grows down from 0 for a value below it; a gap draws none.
        assert_eq!(
            ids(&bars),
            [
                "x-0", "x-1", "x-2", "b-0-0", "b-0-1", "b-1-0", "b-2-0", "b-2-1"
            ]
        );
        let answer = &bars.adds["chart"];
        let [_, top, _, height] = plot(answer);
        let [from, to] = axis(answer, "y");
        let zero_at = top + height - (0.0 - from) / (to - from) * height;
        let down = [0, 1, 2, 3].map(|at| shape(&bars, "b-2-0")["rect"][at].as_f64().unwrap());
        assert!((down[1] - zero_at).abs() < 0.02, "{down:?} {zero_at}");
        assert!((data_at(answer, [0.0, down[1] + down[3]])[1] + 4.0).abs() < 0.01);
        assert_eq!(shape(&bars, "b-2-1")["fill"], "orange");
        assert_eq!(shape(&bars, "b-2-1")["tip"], "load 2: other 3");
        // A legend with two series: a swatch and the name of each.
        let legend: Vec<&Value> = shapes(&bars)
            .iter()
            .filter(|shape| shape["rect"].is_array() && shape.get("id").is_none())
            .map(|shape| &shape["fill"])
            .collect();
        assert_eq!(legend, [&json!("blue"), &json!("orange")]);
        assert!(
            shapes(&scatter)
                .iter()
                .all(|shape| shape["text"] != "seconds"
                    || shape["align"] != "left"
                    || shape["size"] != SMALL),
            "no legend for one series"
        );
    }

    #[test]
    fn a_data_point_goes_to_the_drawing_and_back_by_the_answers_plot() {
        let dir = TestDir::new("chart-back");
        let csv = "commit,tests\n890c0e8,702\nb318b45,791\ne1b2abf,818\nb202f08,901\n#53,958\n";
        let numeric = "t,v\n0.5,-3\n1.25,7.5\n4,2\n";

        for (text, more, kind) in [
            (csv, &["--kind", "line"][..], "line"),
            (csv, &[][..], "bar"),
            (numeric, &[][..], "line"),
            (
                numeric,
                &["--kind", "scatter", "--size", "500x300"][..],
                "scatter",
            ),
        ] {
            let written = charted(&dir, "back.csv", text, more).unwrap();
            let answer = &written.adds["chart"];
            assert_eq!(answer["kind"], kind);
            let rows = answer["rows"].as_u64().unwrap() as usize;
            let read = Data::read(
                &["c".to_owned(), "v".to_owned()],
                &[],
                None,
                &words(&["plot", "--stdin"]),
            );
            assert!(read.is_err(), "an empty table is refused");
            for row in 0..rows {
                // A dot's centre, or a bar's top middle, read back as the row's x and value.
                let (point, value_at) = if kind == "bar" {
                    let rect = [0, 1, 2, 3].map(|at| {
                        shape(&written, &format!("b-{row}-0"))["rect"][at]
                            .as_f64()
                            .unwrap()
                    });
                    ([rect[0] + rect[2] / 2.0, rect[1]], 1)
                } else {
                    let circle = &shape(&written, &format!("p-{row}-0"))["circle"];
                    (
                        [circle[0].as_f64().unwrap(), circle[1].as_f64().unwrap()],
                        1,
                    )
                };
                let [x, y] = data_at(answer, point);
                let table = content::load(
                    "table",
                    Some(dir.join("back.csv").to_str().unwrap()),
                    None,
                    &Env::default(),
                )
                .unwrap();
                let Content::Table { rows: cells, .. } = table else {
                    unreachable!()
                };
                let Read::Number(want) = number(&cells[row][value_at]) else {
                    panic!("{row}")
                };
                let [_, _, _, height] = plot(answer);
                let [from, to] = axis(answer, "y");
                assert!(
                    (y - want).abs() <= 0.006 * (to - from) / height + 1e-9,
                    "{kind} row {row}: {y} for {want}"
                );
                if answer["x"]["categories"].is_array() {
                    assert!((x - row as f64).abs() < 0.01, "{kind} row {row}: {x}");
                } else {
                    let Read::Number(want_x) = number(&cells[row][0]) else {
                        panic!("{row}")
                    };
                    let [x_from, x_to] = axis(answer, "x");
                    let [_, _, width, _] = plot(answer);
                    assert!(
                        (x - want_x).abs() <= 0.006 * (x_to - x_from) / width + 1e-9,
                        "{x} for {want_x}"
                    );
                }
            }
        }
    }

    #[test]
    fn each_refusal_says_its_row_and_column_with_a_hint() {
        let good = "x,a\n1,2\n2,3\n";
        for (text, more, says, hint) in [
            (
                "x,a\n1,2\n2,41s\n",
                &["--y", "a"][..],
                "row 2, line 3 of the file, column `a`: the cell holds `41s`",
                "leave the cell empty",
            ),
            (
                "x,a\n1,2\n2,41s\n",
                &[][..],
                "no column of numbers besides x, `x`, to draw as a series: row 2, line 3 of the file, column `a`, \
                 holds `41s`",
                "name the series with --y",
            ),
            ("x,a\n1,2\n2,1,000\n", &[][..], "", ""),
            (
                "x,a,b\n1,2,3\n2,3,true\n",
                &["--y", "b"][..],
                "row 2, line 3 of the file, column `b`: the cell holds `true`",
                "a gap",
            ),
            (
                "x,a\n1,2\n,3\n",
                &[][..],
                "row 2, line 3 of the file, column `x`: the cell is empty",
                "give the row its x",
            ),
            (
                "x,a\nmon,2\ntue,3\n",
                &["--kind", "scatter"][..],
                "row 1, line 2 of the file, column `x`: the cell holds `mon`, which is not a number, and a scatter \
                 needs a numeric x",
                "--kind line or bar",
            ),
            (
                good,
                &["--x", "when"][..],
                "`--x when` names no column",
                "`x`, `a`",
            ),
            (
                good,
                &["--y", "b"][..],
                "`--y b` names no column",
                "`x`, `a`",
            ),
            (
                good,
                &["--y", "x"][..],
                "`--y x` names the x column",
                "another column",
            ),
            (
                good,
                &["--y", "a", "--y", "a"][..],
                "`--y a` is given twice",
                "canvas chart",
            ),
            (
                "x,a\n1,one\n2,two\n",
                &[][..],
                "no column of numbers besides x, `x`",
                "--y",
            ),
            (
                "x,a,b\n1,,2\n2,,3\n",
                &["--y", "a"][..],
                "column `a` holds no number",
                "--y",
            ),
            (
                "x,a\n",
                &[][..],
                "the table has no rows",
                "a row for each x",
            ),
            (
                good,
                &["--kind", "pie"][..],
                "`--kind` is line, bar or scatter, not `pie`",
                "canvas chart",
            ),
            (
                good,
                &["--size", "100x100"][..],
                "`--size 100x100` is out of range",
                "canvas chart",
            ),
            (
                good,
                &["--size", "wide"][..],
                "such as 960x540, not `wide`",
                "canvas chart",
            ),
            (good, &["--stdin"][..], "and was given both", "canvas chart"),
        ] {
            if says.is_empty() {
                // A row of more cells than the header names is the table's own fault, as `item put` reads it.
                assert_eq!(refusal(text, more).code, Code::BadContent);
                continue;
            }
            let failure = refusal(text, more);
            assert_eq!(failure.code, Code::BadArguments, "{more:?}");
            assert!(
                failure.message.contains(says),
                "{more:?}: {}",
                failure.message
            );
            assert!(failure.hint.contains(hint), "{more:?}: {}", failure.hint);
        }
        let none = write(&words(&["plot"]), &Env::default()).unwrap_err();
        assert!(none.message.contains("needs a table"), "{}", none.message);

        // Nine series, and each kind past its limit.
        let nine = format!(
            "x,{}\n1,{}\n",
            (0..9)
                .map(|at| format!("s{at}"))
                .collect::<Vec<_>>()
                .join(","),
            ["1"; 9].join(",")
        );
        let failure = refusal(&nine, &[]);
        assert!(
            failure.message.contains("9 series") && failure.hint.contains("at most 8"),
            "{failure:?}"
        );
        let rows = |count: usize, x: &dyn Fn(usize) -> String| {
            let mut text = String::from("x,a\n");
            for row in 0..count {
                text.push_str(&format!("{},{row}\n", x(row)));
            }
            text
        };
        for (text, more, says) in [
            (
                rows(MOST_LINE_ROWS + 1, &|row| row.to_string()),
                &[][..],
                "2001 rows, and a line chart draws at most 2000",
            ),
            (
                rows(MOST_BAR_ROWS + 1, &|row| format!("c{row}")),
                &[][..],
                "101 rows, and a bar chart draws at most 100",
            ),
            (
                rows(MOST_SCATTER_POINTS + 1, &|row| row.to_string()),
                &["--kind", "scatter"][..],
                "5001 points, and a scatter chart draws at most 5000",
            ),
        ] {
            let failure = refusal(&text, more);
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(failure.hint.contains("fewer rows"), "{}", failure.hint);
        }
    }

    #[test]
    fn a_number_is_a_json_number_or_words_that_read_as_one() {
        for (text, read) in [
            ("1", Some(1.0)),
            ("-2.5", Some(-2.5)),
            ("1e3", Some(1000.0)),
            (" +.5 ", Some(0.5)),
            ("3.", Some(3.0)),
            ("2E-2", Some(0.02)),
            ("inf", None),
            ("NaN", None),
            ("1,000", None),
            ("41 s", None),
            ("1e", None),
            ("e3", None),
            ("0x10", None),
            ("--1", None),
            ("1.2.3", None),
            ("1e999", None),
        ] {
            assert_eq!(read_number(text), read, "{text}");
        }
        let json: Cell = serde_json::from_str("12.5").unwrap();
        assert_eq!(number(&json), Read::Number(12.5));
        assert_eq!(number(&Cell::Empty), Read::Empty);
        assert_eq!(number(&Cell::Text("  ".to_owned())), Read::Empty);
        assert_eq!(number(&Cell::Bool(true)), Read::Other);
    }

    /// The shapes and the points of the chart `written`, as the protocol counts them.
    fn budget(written: &Written) -> (usize, usize) {
        counted(shapes(written))
    }

    #[test]
    fn each_kind_at_its_limit_reads_within_the_budget_of_one_document() {
        let dir = TestDir::new("chart-limits");
        let table = |rows: usize, series: usize, cell: &dyn Fn(usize, usize) -> String| {
            let mut text = format!(
                "x,{}\n",
                (0..series)
                    .map(|at| format!("series {at}"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            for row in 0..rows {
                let cells: Vec<String> = (0..series).map(|at| cell(row, at)).collect();
                text.push_str(&format!("{row},{}\n", cells.join(",")));
            }
            text
        };
        let wave = |row: usize, at: usize| {
            format!("{:.3}", ((row * (at + 1)) as f64 / 50.0).sin() * 100.0)
        };

        // A line chart of 2,000 rows of 8 series: a polyline a series and a band a row.
        let line = charted(
            &dir,
            "line.csv",
            &table(MOST_LINE_ROWS, MOST_SERIES, &wave),
            &[],
        )
        .unwrap();
        let (shapes_line, points_line) = budget(&line);
        // The same with every third value a gap, its values in runs of two; and with a lone value between every
        // two gaps, each a dot of its own, the most lone values that fit.
        let runs = charted(
            &dir,
            "runs.csv",
            &table(MOST_LINE_ROWS, MOST_SERIES, &|row, at| {
                if row % 3 == 2 {
                    String::new()
                } else {
                    wave(row, at)
                }
            }),
            &[],
        )
        .unwrap();
        let lone = charted(
            &dir,
            "lone.csv",
            &table(MOST_LINE_ROWS, MOST_SERIES, &|row, at| {
                if row % 3 == 0 {
                    wave(row, at)
                } else {
                    String::new()
                }
            }),
            &[],
        )
        .unwrap();
        // A lone value between every two rows of 8 series is past the shapes of one drawing, and refused.
        let alternating = charted(
            &dir,
            "alternating.csv",
            &table(MOST_LINE_ROWS, MOST_SERIES, &|row, at| {
                if row % 2 == 0 {
                    wave(row, at)
                } else {
                    String::new()
                }
            }),
            &[],
        )
        .unwrap_err();
        // A bar chart of 100 rows of 8 series; a scatter of 5,000 points, 625 rows of 8 series.
        let bars = charted(
            &dir,
            "bars.csv",
            &table(MOST_BAR_ROWS, MOST_SERIES, &wave),
            &["--kind", "bar"],
        )
        .unwrap();
        let scatter = charted(
            &dir,
            "scatter.csv",
            &table(MOST_SCATTER_POINTS / MOST_SERIES, MOST_SERIES, &wave),
            &["--kind", "scatter"],
        )
        .unwrap();

        let worst = [
            ("line", budget(&line)),
            ("line in runs of two", budget(&runs)),
            ("line of lone values", budget(&lone)),
            ("bar", budget(&bars)),
            ("scatter", budget(&scatter)),
        ];
        eprintln!("shapes and points at each kind's limit: {worst:?}");
        for (kind, (shapes, points)) in worst {
            assert!(
                shapes <= MAX_DRAW_SHAPES && points <= MAX_DRAW_POINTS,
                "{kind}: {shapes} {points}"
            );
        }
        assert!(
            shapes_line < 2_100 && points_line > MOST_LINE_ROWS * MOST_SERIES,
            "{shapes_line} {points_line}"
        );
        assert_eq!(alternating.code, Code::BadArguments);
        assert!(
            alternating
                .message
                .contains("a drawing holds at most 10000 shapes"),
            "{}",
            alternating.message
        );
        assert_eq!(scatter.adds["chart"]["series"][7]["points"], 625);
        assert!(ids(&scatter).contains(&"p-624-7"));
        assert!(ids(&bars).contains(&"b-99-7"));
        // 100 categories on about 900 points, 9 a category, and labels of up to 15 points with 8 between them: every
        // third one labelled, from the first.
        let labelled = shapes(&bars)
            .iter()
            .filter(|shape| shape["valign"] == "top")
            .count();
        assert_eq!(labelled, 34);
    }

    #[test]
    fn a_line_longer_than_a_shape_holds_is_split_into_polylines_that_share_their_ends() {
        let points: Vec<[f64; 2]> = (0..10_000).map(|at| [at as f64, 0.0]).collect();

        let parts = pieces(&points);

        assert_eq!(
            parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            [
                MAX_SHAPE_POINTS,
                MAX_SHAPE_POINTS,
                10_000 - 2 * MAX_SHAPE_POINTS + 2
            ]
        );
        for pair in parts.windows(2) {
            assert_eq!(pair[0].last(), pair[1].first());
        }
        assert_eq!(pieces(&points[..2]).len(), 1);
        assert!(pieces(&points[..1]).is_empty());
    }

    #[test]
    fn write_puts_the_drawing_in_a_file_that_reads_as_a_draw_items_content_and_applies_nothing() {
        let dir = TestDir::new("chart-write");
        let table = dir.join("t.csv");
        std::fs::write(&table, "commit,tests\na,702\nb,791\n").unwrap();
        let out = dir.join("chart.json");
        let line = |more: &[&str]| {
            let mut line = vec![
                "--file",
                table.to_str().unwrap(),
                "--write",
                out.to_str().unwrap(),
            ];
            line.extend(more);
            words(&line)
        };

        let answer = write_file(&line(&[]), &Env::default()).unwrap().unwrap();
        let applied = write(
            &words(&["plot", "--file", table.to_str().unwrap()]),
            &Env::default(),
        )
        .unwrap();

        assert_eq!(answer["file"], out.to_str().unwrap());
        // The same answer as without it, but for the item and what it sends, as there is none: the actions to give
        // the item one makes of the file in their place.
        let mut without = applied.adds["chart"].clone();
        let fields = without.as_object_mut().unwrap();
        assert_eq!(fields.remove("item"), Some(json!("chart")));
        assert_eq!(fields.remove("sends"), Some(json!("point")));
        fields.insert("do".to_owned(), json!([{"send": "point"}]));
        assert_eq!(answer["chart"], without);
        let bytes = std::fs::read(&out).unwrap();
        let drawing = read_draw(&bytes).unwrap();
        assert_eq!(drawing.view, [0.0, 0.0, 960.0, 540.0]);
        let mut content = applied.document["items"][0]["content"].clone();
        content.as_object_mut().unwrap().remove("kind");
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), content);
        Content::Draw(drawing).check().unwrap();
        // As a document's item reads it from the file, with the answer's `do`.
        let document = json!({"items": [{"id": "chart", "do": answer["chart"]["do"], "content": {
            "kind": "draw", "file": out.to_str().unwrap()
        }}]});
        let read = document::read_text(&document.to_string(), &Env::default());
        assert!(read.is_ok(), "{read:?}");
        assert!(write_file(&words(&["plot", "--stdin"]), &Env::default()).is_none());
        // No board with --write, and nothing that is for a board applied.
        for (more, says) in [
            (&["--show"][..], "`--show`"),
            (&["--snapshot", "x.png"][..], "`--snapshot`"),
            (&["--session", "s1"][..], "`--session`"),
            (&["plot"][..], "was given the board `plot`"),
        ] {
            let failure = write_file(&line(more), &Env::default())
                .unwrap()
                .unwrap_err();
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(
                failure.hint.contains("(<board> | --write <path>)"),
                "{}",
                failure.hint
            );
        }
        // Without --write, a board is needed.
        let unnamed = board(&words(&["--stdin"])).unwrap_err();
        assert!(
            unnamed.message.contains("needs <board>") && unnamed.message.contains("--write <path>"),
            "{}",
            unnamed.message
        );
        let nowhere = write_file(
            &words(&[
                "--stdin",
                "--write",
                dir.join("no/such/dir.json").to_str().unwrap(),
            ]),
            &Env::default(),
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(nowhere.code, Code::Io);
    }

    #[test]
    fn long_names_are_cut_and_many_categories_are_labelled_every_nth() {
        let dir = TestDir::new("chart-names");
        let long = "a very long name of a series that goes on";
        let mut csv = format!("when,{long},b,c,d,e,f,g,h\n");
        for row in 0..30 {
            csv.push_str(&format!(
                "day number {row} of the month,1,2,3,4,5,6,7,{row}\n"
            ));
        }

        let small = charted(
            &dir,
            "names.csv",
            &csv,
            &["--size", "320x200", "--kind", "line"],
        )
        .unwrap();

        let texts: Vec<&str> = shapes(&small)
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();
        assert!(texts.iter().all(|text| !text.contains(long)), "{texts:?}");
        assert!(
            texts.iter().any(|text| text.ends_with('\u{2026}')),
            "{texts:?}"
        );
        let answer = &small.adds["chart"];
        let [_, top, width, height] = plot(answer);
        assert!(
            top <= 8.0 + 3.0 * TOP_LINE + 6.0 && height >= 80.0 && width > 200.0,
            "{answer}"
        );
        let labelled = shapes(&small)
            .iter()
            .filter(|shape| shape["valign"] == "top")
            .count();
        assert!((1..30).contains(&labelled), "{labelled}");
        assert_eq!(
            shape(&small, "p-0-0")["tip"],
            "when day number 0 of the month: a very long name of a series that goes\u{2026} 1"
        );
    }

    /// The extent of each text of `written`, `[left, top, right, bottom]`, by the kit's estimate of its width,
    /// [`CHARACTER`] of its size a character, and its size as its height, placed as its `align` and `valign` say.
    fn extents(written: &Written) -> Vec<(String, [f64; 4])> {
        shapes(written)
            .iter()
            .filter_map(|shape| {
                let text = shape["text"].as_str()?;
                let size = shape["size"].as_f64().unwrap();
                let [x, y] = [0, 1].map(|at| shape["at"][at].as_f64().unwrap());
                let (across, down) = (width(text, size), size);
                let left = match shape["align"].as_str() {
                    Some("left") => x,
                    Some("right") => x - across,
                    _ => x - across / 2.0,
                };
                let top = match shape["valign"].as_str() {
                    Some("top") => y,
                    Some("bottom") => y - down,
                    _ => y - down / 2.0,
                };
                Some((text.to_owned(), [left, top, left + across, top + down]))
            })
            .collect()
    }

    #[test]
    fn every_text_is_whole_inside_the_view_and_each_x_label_centred_on_its_tick() {
        let dir = TestDir::new("chart-edges");
        let numeric = |from: f64, to: f64, steps: usize| {
            let mut text = String::from("x,v\n");
            for at in 0..=steps {
                let x = from + (to - from) * at as f64 / steps as f64;
                text.push_str(&format!("{x},{}\n", at % 7));
            }
            text
        };
        let mut categories = String::from("name,v\n");
        for row in 0..MOST_BAR_ROWS {
            // 16 characters each, the most a category's label shows uncut.
            categories.push_str(&format!("category {row:07},{}\n", row % 10));
        }
        let cases = [
            ("0 to 100000", numeric(0.0, 100_000.0, 10), &[][..]),
            ("x 1e6 to 1.002e6", numeric(1e6, 1.002e6, 10), &[][..]),
            (
                "epoch seconds",
                numeric(1_765_497_600.0, 1_765_584_000.0, 24),
                &[][..],
            ),
            ("YYYYMMDD", numeric(20_261_201.0, 20_261_231.0, 30), &[][..]),
            (
                "negative to positive",
                numeric(-1.25e-5, 3.5e-5, 8),
                &[][..],
            ),
            (
                "100 categories of 16 characters",
                categories.clone(),
                &[][..],
            ),
            (
                "100 categories as a line",
                categories,
                &["--kind", "line"][..],
            ),
        ];
        for (case, text, more) in &cases {
            for size in [[960.0, 540.0], [320.0, 200.0], [2048.0, 300.0]] {
                let size_word = format!("{}x{}", size[0], size[1]);
                let mut line = more.to_vec();
                line.extend(["--size", size_word.as_str()]);
                let written = charted(&dir, "edges.csv", text, &line).unwrap();
                let texts = extents(&written);
                let [mut least, mut most] = [f64::INFINITY, f64::NEG_INFINITY];
                for (text, [left, top, right, bottom]) in &texts {
                    assert!(
                        *left >= 0.0 && *top >= 0.0 && *right <= size[0] && *bottom <= size[1],
                        "{case} at {size_word}: `{text}` from {left}, {top} to {right}, {bottom}"
                    );
                    (least, most) = (least.min(*left), most.max(*right));
                }
                // Each x label centred on its tick, under the plot.
                let ticks: Vec<f64> = shapes(&written)
                    .iter()
                    .filter_map(|shape| {
                        let line = shape["line"].as_array()?;
                        (line[0] == line[2] && shape["opacity"].is_null())
                            .then(|| line[0].as_f64().unwrap())
                    })
                    .collect();
                let labelled: Vec<&Value> = shapes(&written)
                    .iter()
                    .filter(|shape| shape["valign"] == "top")
                    .collect();
                assert!(labelled.len() >= 2, "{case}");
                for label in labelled {
                    let x = label["at"][0].as_f64().unwrap();
                    assert!(ticks.contains(&x), "{case}: {label} on no tick");
                }
                if size == [960.0, 540.0] {
                    eprintln!(
                        "{case}: texts from {least:.2} to {most:.2} of {}; plot {}",
                        size[0], written.adds["chart"]["plot"]
                    );
                }
            }
        }
    }

    #[test]
    fn the_y_axis_has_5_to_9_ticks_and_one_value_3() {
        for (low, high, ticks) in [
            (
                0.0,
                15.0,
                vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0],
            ),
            (0.0, 1.5, vec![0.0, 0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 1.4, 1.6]),
            (
                0.0,
                150.0,
                vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0, 120.0, 140.0, 160.0],
            ),
            (
                0.0,
                0.15,
                vec![0.0, 0.02, 0.04, 0.06, 0.08, 0.1, 0.12, 0.14, 0.16],
            ),
            (
                0.0,
                1.5e6,
                vec![0.0, 2e5, 4e5, 6e5, 8e5, 1e6, 1.2e6, 1.4e6, 1.6e6],
            ),
        ] {
            assert_eq!(y_scale(low, high).ticks, ticks, "{low} to {high}");
        }
        // Many ranges, from a generator of numbers of its own: each 5 to 9 ticks, holding its values but for the
        // rounding of their last digits, at a step of 1, 2 or 5 times a power of ten.
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut counts = [0_usize; 10];
        for round in 0..200_000 {
            let mut low = (next() * 2.0 - 1.0) * 10f64.powf(next() * 21.0 - 9.0);
            if round % 3 == 0 {
                low = 0.0;
            }
            let high = if round % 10 == 1 {
                low + [1.0, 1.5, 15.0, 0.15, 3.0, 7.0, 30.0, 75.0][round % 8]
            } else {
                low + next() * 10f64.powf(next() * 21.0 - 9.0)
            };
            if one_value(low, high) {
                assert_eq!(y_scale(low, high).ticks.len(), 3, "{low} to {high}");
                continue;
            }
            let scale = y_scale(low, high);
            let step = scale.step.size();
            assert!(
                (LEAST_Y_TICKS..=MOST_Y_TICKS + 1).contains(&scale.ticks.len()),
                "{low} to {high}: {scale:?}"
            );
            assert!(
                scale.from <= low + 3e-9 * step && scale.to >= high - 3e-9 * step,
                "{low} to {high}: {scale:?}"
            );
            assert!([1.0, 2.0, 5.0].contains(&scale.step.m), "{scale:?}");
            counts[scale.ticks.len()] += 1;
        }
        eprintln!("y ticks over 200000 ranges, by count: {counts:?}");
    }

    #[test]
    fn an_axis_labels_its_ticks_in_one_form_from_its_largest() {
        for (step, first, last, labels) in [
            (Step { m: 5.0, e: 5 }, 1.0, 3.0, vec!["5e5", "1e6", "1.5e6"]),
            (
                Step { m: 5.0, e: -4 },
                -2.0,
                -1.0,
                vec!["-0.0010", "-0.0005"],
            ),
            (
                Step { m: 2.0, e: 2 },
                4_999.0,
                5_001.0,
                vec!["9.998e5", "1e6", "1.0002e6"],
            ),
            (
                Step { m: 2.0, e: -4 },
                -2.0,
                2.0,
                vec!["-4e-4", "-2e-4", "0", "2e-4", "4e-4"],
            ),
            (
                Step { m: 2.0, e: 5 },
                0.0,
                4.0,
                vec!["0", "200000", "400000", "600000", "800000"],
            ),
        ] {
            assert_eq!(Scale::of(step, first, last).labels(), labels, "{step:?}");
        }
    }

    #[test]
    fn a_refusal_counts_its_row_from_1_as_the_table_does_with_its_line_for_csv() {
        let json = r#"{"columns": ["x", "a"], "rows": [[1, 2], [2, "41s"]]}"#;
        let failure = refusal(json, &["--y", "a"]);
        assert!(
            failure
                .message
                .starts_with("row 2, column `a`: the cell holds `41s`"),
            "{}",
            failure.message
        );
        assert!(failure.hint.contains("counted from 1"), "{}", failure.hint);
        // A blank line, and a cell over two lines, before the row: its line is where the file has it.
        let failure = refusal("x,a\n1,2\n\n\"two\nlines\",3\n4,x\n", &["--y", "a"]);
        assert!(
            failure
                .message
                .starts_with("row 3, line 6 of the file, column `a`"),
            "{}",
            failure.message
        );
        // The table's own check, of a ragged row, counts the same row as the same number.
        let ragged = refusal("x,a\n1,2,3\n", &[]);
        assert!(ragged.message.contains("row 1 has 3 cells"), "{ragged:?}");
    }

    #[test]
    fn a_value_past_1e300_in_size_is_refused_at_its_cell() {
        for (text, more, says) in [
            (
                "x,a\n1,2\n2,-1e301\n",
                &[][..],
                "row 2, line 3 of the file, column `a`: the cell holds `-1e301`",
            ),
            (
                "x,a\n1e301,2\n2,3\n",
                &[][..],
                "row 1, line 2 of the file, column `x`: the cell holds `1e301`",
            ),
        ] {
            let failure = refusal(text, more);
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(failure.hint.contains("other units"), "{}", failure.hint);
        }
        let dir = TestDir::new("chart-large");
        // At 1e300 the axis still ends on ticks, and as categories a large x is a name.
        let largest = charted(&dir, "l.csv", "x,a\n1,-1e300\n2,1e300\n", &[]).unwrap();
        let [from, to] = axis(&largest.adds["chart"], "y");
        assert!(from.is_finite() && to.is_finite() && from <= -1e300 && to >= 1e300);
        let names = charted(&dir, "n.csv", "x,a\n1e301,2\n2,3\n", &["--kind", "bar"]).unwrap();
        assert_eq!(names.adds["chart"]["x"]["categories"][0], "1e301");
    }

    #[test]
    fn a_tip_says_each_value_as_its_cell_writes_it_with_its_unit_and_is_cut_at_4096_bytes() {
        let dir = TestDir::new("chart-tips");
        let json =
            r#"{"columns": ["x", "v"], "rows": [[1, 1.6e-19], [2.5, 6.02e23], [3, " 41 "]]}"#;

        let written = charted(&dir, "t.json", json, &["--y-unit", "C"]).unwrap();

        assert_eq!(shape(&written, "p-0-0")["tip"], "v: x 1, y 1.6e-19 C");
        assert_eq!(shape(&written, "p-1-0")["tip"], "v: x 2.5, y 6.02e+23 C");
        assert_eq!(shape(&written, "p-2-0")["tip"], "v: x 3, y 41 C");
        assert_eq!(shape(&written, "x-1")["tip"], "x 2.5\nv: 6.02e+23 C");
        // A unit past 40 characters and a label past 100 are refused at their option.
        for (option, long, says) in [
            ("--y-unit", "u".repeat(41), "`--y-unit` holds 41 characters"),
            ("--x-unit", "é".repeat(41), "`--x-unit` holds 41 characters"),
            (
                "--x-label",
                "l".repeat(101),
                "`--x-label` holds 101 characters",
            ),
            (
                "--y-label",
                "l".repeat(101),
                "`--y-label` holds 101 characters",
            ),
        ] {
            let failure = refusal("x,a\n1,2\n", &[option, long.as_str()]);
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(!failure.hint.is_empty());
        }
        assert!(charted(&dir, "t.csv", "x,a\n1,2\n", &["--y-unit", &"u".repeat(40)]).is_ok());
        // A number of thousands of digits is its cell's words, and every tip is cut at 4,096 bytes.
        let long = format!("0.{}1", "0".repeat(5_000));
        let csv = format!("x,a,b\n1,{long},2\n2,3,{long}\n");
        let written = charted(&dir, "long.csv", &csv, &["--y-unit", &"u".repeat(40)]).unwrap();
        let bars = charted(&dir, "long.csv", &csv, &["--kind", "bar"]).unwrap();
        for written in [&written, &bars] {
            let tips: Vec<&str> = shapes(written)
                .iter()
                .filter_map(|shape| shape["tip"].as_str())
                .collect();
            assert!(tips.iter().all(|tip| tip.len() <= MAX_LABEL_BYTES));
            assert!(tips.iter().any(|tip| tip.len() > 4_000), "{tips:?}");
        }
    }

    #[test]
    fn a_bar_chart_has_a_band_over_each_category_and_a_bar_of_0_is_a_line_of_1_point() {
        let dir = TestDir::new("chart-bands");
        let csv = "build,seconds,other\na,41,0\nb,,-0.0001\nc,0,3\n";

        let written = charted(&dir, "b.csv", csv, &["--y-unit", "s"]).unwrap();

        let answer = &written.adds["chart"];
        let [left, top, width, height] = plot(answer);
        let rect =
            |id: &str| [0, 1, 2, 3].map(|at| shape(&written, id)["rect"][at].as_f64().unwrap());
        // The bands, the plot's height, side by side over the plot's width, under the bars.
        let ids = ids(&written);
        assert_eq!(&ids[..3], ["x-0", "x-1", "x-2"]);
        assert_eq!(rect("x-0")[0], left);
        assert!((rect("x-2")[0] + rect("x-2")[2] - (left + width)).abs() < 0.02);
        for row in 0..3 {
            let band = rect(&format!("x-{row}"));
            assert_eq!((band[1], band[3]), (top, height));
            assert!((band[2] - width / 3.0).abs() < 0.02);
        }
        assert_eq!(shape(&written, "x-0")["opacity"], 0.0);
        assert_eq!(
            shape(&written, "x-1")["tip"],
            "build b\nseconds: no value\nother: -0.0001 s"
        );
        // A bar of 0 a line 1 point high at the base, and one shorter than a point out the way it grows.
        let [from, to] = axis(answer, "y");
        let zero_at = top + height - (0.0 - from) / (to - from) * height;
        let zero = rect("b-2-0");
        assert_eq!(zero[3], 1.0);
        assert!((zero[1] + 0.5 - zero_at).abs() < 0.02, "{zero:?} {zero_at}");
        let short = rect("b-1-1");
        assert_eq!(short[3], 1.0);
        assert!((short[1] - zero_at).abs() < 0.02, "{short:?} {zero_at}");
        assert_eq!(shape(&written, "b-2-0")["tip"], "build c: seconds 0 s");
    }

    #[test]
    fn a_line_charts_lines_are_all_under_its_dots() {
        let dir = TestDir::new("chart-order");
        let csv = "x,a,b,c\n1,1,3,2\n2,3,1,2\n3,1,3,2\n";

        let written = charted(&dir, "o.csv", csv, &[]).unwrap();

        let kinds: Vec<&str> = shapes(&written)
            .iter()
            .filter_map(|shape| {
                if shape["polyline"].is_array() {
                    Some("line")
                } else if shape["circle"].is_array() {
                    Some("dot")
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(kinds, [["line"; 3].as_slice(), &["dot"; 9]].concat());
    }
}
