//! The guitar boards (docs/plan.md, use 1, "Practising guitar"): `canvas guitar chord`, a box for each chord with its
//! fingering ([`chord`]); `canvas guitar scale`, a scale's notes on a fretboard ([`scale`]); `canvas guitar circle`,
//! the circle of fifths with a key marked ([`circle`]); and `canvas guitar progression`, a board that plays a song's
//! chords at a tempo the person sets ([`progression`], the song read by [`song`]).
//!
//! Everything about music is here, on the command line's side, and the canvas only draws shapes: [`theory`] holds the
//! notes and how they are spelled, chords, scales and keys; [`voicing`] where a chord's notes sit on the neck; and
//! [`picture`] the drawings. Each command writes the whole board, as `canvas chat` does, so that the same command again
//! makes it anew, and adds to the answer what an agent needs next without reading the board back: the items' ids and
//! what each shows. Standard tuning only, E A D G B E from the low string up.

pub mod chord;
pub mod circle;
pub mod picture;
pub mod progression;
pub mod scale;
pub mod song;
pub mod theory;
pub mod voicing;

use symbios_canvas_protocol::{Failure, Id};

use crate::commands::{SESSION, SNAPSHOT};
use crate::words::{Takes, Words, id};

/// What `canvas guitar chord` takes.
pub const CHORD_TAKES: Takes = Takes {
    name: "guitar chord",
    usage: "canvas guitar chord <board> <chord>... [--all] [--left-handed] [--title <title>] [--show] [--snapshot \
            <path>] [--session <session>]",
    arguments: &["<board>", "<chord>..."],
    values: &["title", SNAPSHOT, SESSION],
    flags: &["all", "left-handed", "show"],
    repeats: &[],
};

/// What `canvas guitar chord` does, as `canvas help` says it.
pub const CHORD_DOES: &str = "write a board of chord boxes, one for each chord, 1 to 24, in rows of up to six, the \
                              items `chord-1` and on: each box a fingering of its chord, with the chord's name on \
                              top, the nut or the first fret's number, a dot with its finger for each fretted note, a \
                              barre as one bar, a ring over each open string and a cross over each muted one, and the \
                              notes under the strings, the root's dots orange and the others blue, each with a tip; \
                              its caption names the chord in words, with its notes. A chord is its root, A to G with \
                              up to two # or b, then its quality: nothing, maj, Maj or M; m, min, mi or -; dim, ° or \
                              o; aug or +; sus2; sus4 or sus; 5; 6; m6 or mi6; 7; maj7, Maj7, M7 or Δ; m7, min7, mi7 \
                              or -7; m7b5, mi7b5 or ø; dim7, °7 or o7; 7sus4 or 7sus; add9; or 9; then, for a slash \
                              chord, / and its bass, such as D/F#. A box shows the chord's open fingering when it has \
                              one, else its barre shape lowest on the neck, one with fingers before one without; \
                              --all shows every fingering the kit knows for each chord, one row a chord, at most 48 \
                              boxes. <name>=<frets> gives a fingering of one's own, a fret or x for each string from \
                              the low E string up, such as Am=x02210, or with dashes when a fret is past 9, such as \
                              Bm=x-14-16-16-15-14: the name is then its label, and names the notes only when the frets \
                              sound that chord, and the fingers are worked out. \
                              --left-handed mirrors the boxes. The board becomes these boxes and nothing else, as \
                              `board apply` makes a board what a document says, titled with the chords unless \
                              --title gives a title; --show brings its tab to the front inside the canvas, and with \
                              --snapshot <path> the board is drawn to that file once it is applied. The answer adds \
                              `chords`: for each box its item, its chord, frets, fingers and notes, each string's \
                              note from the low E string up, the shape it comes from and the first fret it shows";

/// An example of `canvas guitar chord`, as a shell takes it.
pub const CHORD_EXAMPLE: &str = "canvas guitar chord song A7 D7 E7 --show";

/// What `canvas guitar scale` takes.
pub const SCALE_TAKES: Takes = Takes {
    name: "guitar scale",
    usage: "canvas guitar scale <board> <root> [<scale>...] [--frets <last>] [--degrees] [--left-handed] [--title \
            <title>] [--show] [--snapshot <path>] [--session <session>]",
    arguments: &["<board>", "<root>", "[<scale>...]"],
    values: &["frets", "title", SNAPSHOT, SESSION],
    flags: &["degrees", "left-handed", "show"],
    repeats: &[],
};

/// What `canvas guitar scale` does, as `canvas help` says it.
pub const SCALE_DOES: &str = "write a board of one fretboard with a scale's notes, the item `fretboard`: the strings \
                              across, the high E string on top as in tab, the nut on the left, the frets from 0 to 12, \
                              or to --frets <last>, up to 24, with the inlays and the fret numbers; each note of the \
                              scale a dot with its name, or with --degrees its degree (1, b3, 4...), the root's \
                              orange and the others blue, the open strings' left of the nut, each with a tip; its \
                              caption gives the scale's notes. The root is A to G with # or b. The scale is words, \
                              case not counted, and major when none are given: major (ionian), minor (natural minor, \
                              aeolian), harmonic minor, melodic minor, dorian, phrygian, lydian, mixolydian, locrian, \
                              major pentatonic (pentatonic), minor pentatonic, blues (minor blues) or major blues. \
                              --left-handed mirrors the fretboard. The board becomes this fretboard and nothing else, \
                              as `board apply` makes a board what a document says, titled with the root and the scale \
                              unless --title gives a title; --show brings its tab to the front inside the canvas, and \
                              with --snapshot <path> the board is drawn to that file once it is applied. The answer \
                              adds `scale`: the item, the root, the scale, its notes and their degrees, and the last \
                              fret shown";

/// An example of `canvas guitar scale`, as a shell takes it.
pub const SCALE_EXAMPLE: &str = "canvas guitar scale neck A minor pentatonic --frets 15";

/// What `canvas guitar circle` takes.
pub const CIRCLE_TAKES: Takes = Takes {
    name: "guitar circle",
    usage: "canvas guitar circle <board> [<key>...] [--title <title>] [--show] [--snapshot <path>] [--session \
            <session>]",
    arguments: &["<board>", "[<key>...]"],
    values: &["title", SNAPSHOT, SESSION],
    flags: &["show"],
    repeats: &[],
};

/// What `canvas guitar circle` does, as `canvas help` says it.
pub const CIRCLE_DOES: &str = "write a board of the circle of fifths, the item `circle`: the twelve major keys' bands \
                               outside, C at the top and the sharps clockwise, and their relative minors' bands \
                               inside, each with its key signature as its tip. With a key, a root and major or minor \
                               such as A, Am, F# minor or Ebm, the key's band is orange and the bands of its other \
                               major and minor chords lighter, each naming its chord as the key spells it, with its \
                               numeral (I IV V outside and ii iii vi inside for a major key, i iv v inside and III VI \
                               VII outside for a minor one), the key and its signature are in the middle, and the \
                               caption names the key's seven chords and its signature. A key whose signature would \
                               need more than 7 sharps or flats, such as A# major, is refused with the key it sounds \
                               as, Bb. A click on a band sends `key`, its `shape` the band's id, such as major-a or \
                               minor-f-sharp, so that the agent learns which key the person picked. The board becomes \
                               this circle and nothing else, as `board apply` makes a board what a document says, \
                               titled \"Circle of fifths\" unless --title gives a title; --show brings its tab to the \
                               front inside the canvas, and with --snapshot <path> the board is drawn to that file \
                               once it is applied. The answer adds `circle`: the item, what a click sends, and with a \
                               key its name, its signature and its chords, each with its numeral and its band";

/// An example of `canvas guitar circle`, as a shell takes it.
pub const CIRCLE_EXAMPLE: &str = "canvas guitar circle keys F# minor";

/// What `canvas guitar progression` takes.
pub const PROGRESSION_TAKES: Takes = Takes {
    name: "guitar progression",
    usage: "canvas guitar progression <board> (<bars> | --file <path>) [--key <key>] [--tempo <bpm>] [--time <n/d>] \
            [--per-line <n>] [--left-handed] [--title <title>] [--show] [--snapshot <path>] [--session <session>]",
    arguments: &["<board>", "[<bars>...]"],
    values: &[
        "file", "key", "tempo", "time", "per-line", "title", SNAPSHOT, SESSION,
    ],
    flags: &["left-handed", "show"],
    repeats: &[],
};

/// What `canvas guitar progression` does, as `canvas help` says it.
pub const PROGRESSION_DOES: &str = "write a board that plays a song's chords at a tempo the person sets. The song is \
                                    its bars, as one argument with | between them, such as \"A7 | D7 | A7 | E7\", laid \
                                    out 4 bars a line or --per-line <n>, up to 8; or a song file, --file <path>, of \
                                    `title:`, `key:`, `tempo:` and `time:` lines, `[Name]` lines that start a part, \
                                    `#` lines of comments, and lines of bars between |, each a line of the board of up \
                                    to 8 bars. A bar holds one chord, one word a beat with . holding the chord before \
                                    (| C . . G |), or as many chords as divide it evenly (| C G | in 4/4); % repeats \
                                    the bar before and N.C. is no chord. A chord is written as for `guitar chord`, \
                                    frets given included, or, with a key, as a Roman numeral spelled from it: \
                                    uppercase major and lowercase minor, with b or # before it and the quality after \
                                    it, so that I7 IV7 V7 in A are A7 D7 E7, and ii7, iii, vi, bVII and vii° are Bm7, \
                                    C#m, F#m, G and G#dim; a minor key counts its own scale, so that III in A minor is \
                                    C, as bIII is, bVI and bVII are VI and VII, and vii°, vii°7 and viiø7 stand on its \
                                    raised seventh, G#dim, G#dim7 and G#m7b5 in A minor. A slash chord's bass after a \
                                    numeral is a degree of the key, 1 to 7 with b or # before it, so that the song \
                                    moves with --key: IV/6 in A is D/F#, and i/3 in A minor Am/C. A song holds at most \
                                    20 lines of bars, 160 bars, so that its chart is drawn at its full size, and 100 \
                                    changes of chord; a part starts a line. --key, --tempo (30 to 240, 90 when not \
                                    given) and --time (4/4 when not given, up to 16 beats a bar) win over the file's \
                                    head. The board: `play`, a transport for the clock `song`, which loops over the \
                                    whole song; `top`, a button that seeks one bar before the song, or before the part \
                                    looped, and plays; `tempo`, a slider of the value `bpm`, which the clock's tempo \
                                    follows; with two parts or more `loop`, a choice of the value `part`, -1 for the \
                                    whole song or the beat a part starts at, which loops that part, a `part` that \
                                    starts none of the song's parts looping none; `chords`, a strip of the chords, the \
                                    one being played in a frame and the next three to its right, each box with how \
                                    long it lasts, which eases on to the next as each change comes, and \
                                    `chords-<beat>`, the strip of each part's chords, shown while that part loops; and \
                                    `bars`, the song's lines of bars with their chords, their numerals under them when \
                                    the key is known, the bar being played lit and a playhead crossing it. Keys: Space \
                                    plays and pauses, Enter goes from the top, Home to the start of the part looped or \
                                    of the song, ArrowLeft and ArrowRight to the bar before and after, round the part \
                                    looped, ArrowUp and ArrowDown change the tempo by 5. The same command again keeps \
                                    the person's `bpm` and `part`, as any board keeps its values: an agent sets the \
                                    tempo with `canvas state set <board> bpm=100`, follows the clock with `canvas \
                                    state get`, and draws a moment with `canvas snapshot <board> --out <path> --at \
                                    <beats>`. --left-handed mirrors the boxes; the board is titled --title, or the \
                                    file's title, or \"Progression\"; --show brings its tab to the front inside the \
                                    canvas, and with --snapshot <path> the board is drawn to that file once it is \
                                    applied. The answer adds `clock`, `beats`, `bars`, `beats_per_bar`, `parts`, each \
                                    its label and the beats it goes `from` and `to`, and `chords`, each change of \
                                    chord with its beats";

/// An example of `canvas guitar progression`, as a shell takes it.
pub const PROGRESSION_EXAMPLE: &str = "canvas guitar progression blues \"I7 | IV7 | I7 | I7 | IV7 | IV7 | I7 | I7 | \
                                       V7 | IV7 | I7 | V7\" --key A --tempo 90 --show";

/// The board a guitar command applies: the one its words name first.
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.argument(0))
}

/// The lengths of the rows that `count` boxes are laid out in, at most `most` a row: as few rows as hold them, as
/// even as they can be, the longer ones first.
fn row_lengths(count: usize, most: usize) -> Vec<usize> {
    let rows = count.div_ceil(most.max(1)).max(1);
    (0..rows)
        .map(|row| count / rows + usize::from(row < count % rows))
        .collect()
}

/// The shapes and the points of `shapes`, counted as the protocol counts them: a group and the shapes it holds each a
/// shape; a line 2 points, a polyline, a polygon and a curve their points, a group none, any other 1.
#[cfg(test)]
fn counted(shapes: &[serde_json::Value]) -> (usize, usize) {
    shapes.iter().fold((0, 0), |(count, points), shape| {
        let (held, held_points) = shape["group"]
            .as_array()
            .map_or((0, 0), |group| counted(group));
        let own = if shape["line"].is_array() {
            2
        } else if let Some(list) = ["polyline", "polygon", "curve"]
            .iter()
            .find_map(|key| shape[*key].as_array())
        {
            list.len()
        } else {
            usize::from(!shape["group"].is_array())
        };
        (count + 1 + held, points + own + held_points)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shapes and the points of each drawing the guitar command `takes` writes from `line`.
    fn drawn(takes: &Takes, line: &[&str]) -> Vec<(usize, usize)> {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let words = Words::read(takes, &line).unwrap();
        let written = match takes.name {
            "guitar chord" => chord::write(&words),
            "guitar scale" => scale::write(&words),
            _ => circle::write(&words),
        }
        .unwrap();
        written.document["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| counted(item["content"]["shapes"].as_array().unwrap()))
            .collect()
    }

    #[test]
    fn a_box_a_fretboard_and_the_circle_keep_to_few_shapes_and_points() {
        // A7 open, three strings open and one muted; F, six strings fretted under a barre from the nut, the most a
        // box takes; and frets given over five frets, a note on each, which need five fingers and so are drawn with
        // none.
        assert_eq!(
            drawn(&CHORD_TAKES, &["song", "A7", "F", "Y=x12345"]),
            [(17, 38), (23, 44), (15, 38)]
        );
        // A open, its E shape from the fifth fret, its number for the nut, and its A shape from the twelfth.
        assert_eq!(
            drawn(&CHORD_TAKES, &["song", "A", "--all"]),
            [(18, 39), (23, 43), (21, 41)]
        );
        assert_eq!(
            drawn(&SCALE_TAKES, &["neck", "A", "minor", "pentatonic"]),
            [(100, 132)]
        );
        assert_eq!(
            drawn(
                &SCALE_TAKES,
                &["neck", "A", "minor", "pentatonic", "--frets", "24"]
            ),
            [(178, 234)]
        );
        // Seven notes, every open string among them: the most a fretboard takes.
        assert_eq!(
            drawn(&SCALE_TAKES, &["neck", "C", "--frets", "24"]),
            [(228, 284)]
        );
        assert_eq!(drawn(&CIRCLE_TAKES, &["keys"]), [(70, 81)]);
        assert_eq!(drawn(&CIRCLE_TAKES, &["keys", "A"]), [(78, 89)]);
    }

    #[test]
    fn boxes_go_in_as_few_rows_as_hold_them_as_even_as_they_can_be() {
        assert_eq!(row_lengths(1, 6), [1]);
        assert_eq!(row_lengths(6, 6), [6]);
        assert_eq!(row_lengths(7, 6), [4, 3]);
        assert_eq!(row_lengths(13, 6), [5, 4, 4]);
        assert_eq!(row_lengths(24, 6), [6, 6, 6, 6]);
        assert_eq!(row_lengths(0, 6), [0]);
    }
}
