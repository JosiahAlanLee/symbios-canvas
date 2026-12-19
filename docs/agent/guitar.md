# Guitar boards

Read the [quick start](README.md) first.

Six commands each write a whole board for practising guitar, in standard tuning, and their answers say what you need
next without reading the board back. `canvas guitar chord song A7 D7 E7 --show` draws a box for each chord, 1 to 24: the
fingers, a barre, the open and muted strings, the notes under the strings and a tip on each dot, with the chord's notes
in its caption. A chord is a root, a quality in its usual spellings (m, 7, maj7, m7b5, dim7, sus4, add9 and the rest
`canvas help guitar` lists) and a bass after `/`, such as D/F#; `--all` draws every fingering the kit knows, and
`Am=x02210` draws one you give. `canvas guitar scale neck A minor pentatonic` draws a scale's notes on a fretboard, up
to 24 frets, by name or with `--degrees`. `canvas guitar circle keys F# minor` draws the circle of fifths with the key
marked and its chords' numerals on their bands. A click on a band sends `key`, its `shape` the band's id, such as
`major-a` or `minor-f-sharp`; a click between the bands sends one without a `shape`: pass over it. `--left-handed`
mirrors a box and a fretboard, never their words. A word the kit cannot read is refused at that word, with what it
knows.

`canvas guitar progression` writes a board that plays a song's chords: its bars as one argument, `"A7 | D7 | A7 | E7"`,
or a song file with `--file`:

```text
title: Twelve-bar blues in A
key: A
tempo: 90
time: 4/4
# The verse, then the turnaround
[Verse]
| I7 | IV7 | I7 | I7 |
| IV7 | IV7 | I7 | I7 |
[Turnaround]
| V7 | IV7 | I7 | V7 |
```

A line of bars is a line of the board, and `[Name]` starts a part. A bar holds one chord, one word a beat with `.`
holding the chord before (`| C . . G |`), or as many chords as divide it evenly (`| C G |` in 4/4); `%` repeats the bar
before and `N.C.` is no chord. With a key, a numeral stands for a chord, uppercase major and lowercase minor, with `b`
or `#` before it and the quality after it, so that I7 IV7 V7 in A are A7 D7 E7; in a minor key III, VI and VII are the
natural minor's, with a `b` or without (C, F and G in A minor), and vii° stands on the raised seventh (G#dim). After a
numeral, a bass is a degree of the key, IV/6 being D/F# in A, so that `--key` moves the whole song.

Under a line of bars, a `>` line gives the words sung over it, its bars between `|` as the line's are:

```text
[Verse]
| Am | C | Am | C |
> Here we | sing a / line of | words / on the | beat |
> And the | second / verse goes | under / the | first |
```

A bar's words are divided with `/` into as many places as divide the bar evenly, so that each place starts on a beat:
two in 4/4 start on beats 1 and 3, and an empty place sings nothing new. The words before the first `|` are sung before
the line's first beat and drawn left of it. Up to 4 `>` lines under one line of bars are the verses sung over it,
numbered, one under another. The chart draws each run of words under its beat, and widens its bars where words sung fast
need the room, up to the width of a line of 8 bars; past that, a run too long for its place pushes the next one right. A
song's lyrics belong to its writers: keep them in the person's own files, never in a repo. A song holds at most 64 lines
of up to 8 bars, 200 changes of chord, 20 parts and 1,000 runs of words.

The person plays and pauses it with the transport or Space, goes from the top with one bar to count in with its button
or Enter, sets the tempo with the slider or ArrowUp and ArrowDown, steps a bar with ArrowLeft and ArrowRight, and, on a
song of two parts or more, loops one with the `loop` choice, round which the arrows then wrap. A metronome clicks each
beat on the song's clock from the bar that counts in, the bar's first higher, so that it follows all of these, and a
light under the transport steps onto the beat, on a song of at most 1,000 beats with that bar. From the top sounds the
first click itself, and so allows sound on the board; Space plays silently until sound is allowed there, so tell the
person to press From the top. A strip shows the chord being played in a frame and the next three, and eases on as each
change comes, and while a part loops, a strip of that part's own chords, if all the board's drawings fit within what one
document carries. The chart below lights the bar being played, and a playhead crosses it; a chart of more than 6 lines
shows 6, the line being played at the top, and moves on a line as each ends. The board's clock is `song`, and its state
holds `bpm`, the tempo, and `part`: -1 for the whole song, or the beat the part looped starts at.
`canvas state get blues` shows both and where the clock stands; `canvas state set blues bpm=100` sets the tempo, and
`part=32` loops the part that starts at beat 32, as the person's pick does. The answer gives `beats_per_bar` and the
`parts` with the beats each goes `from` and `to`, so that
`canvas snapshot blues --out bars.png --at 0 --at 16 --at 32` shows the board at bars 1, 5 and 9 without moving what the
person sees, and `chords`, the name of each chord once, as a numeral came out in the key. The same command again keeps the person's tempo, part and clock: `--tempo` gives a new board its tempo, and
`state set` changes it on a board in use.

`canvas guitar metronome --tempo 90 --beats 4 --show` writes a metronome on the board `metronome`, or the one `--board`
names: a dot for each beat of the bar, the bar's first ringed in orange, and a light that steps onto the beat the clock
is in; Start and Stop; and a slider for the tempo, from 30 to 300 beats a minute, which ArrowUp and ArrowDown step by 1,
and by 10 with Shift. A bar has 1 to 16 beats. Each beat clicks, the bar's first higher unless `--no-accent`, and the
canvas places each click on the sound device ahead of its beat, so that the clicks keep time whatever the window does.
The person's press of Start allows sound on the board, and its click is the first beat's, so nothing sounds twice as it
starts. Space starts and stops it as well, but makes no click of its own: until sound is allowed on the board, by Start
or by "Allow sound here", Space only lights the beats and the board asks for sound, so tell the person to press Start.
`canvas state set metronome bpm=100` sets the tempo, which the clicks follow at once; the same command again starts from
the tempo it gives, or 90.

`canvas guitar quiz chords G C D Em Am` puts a chord quiz in front of the person and answers it itself, with no turn of
yours between the questions ([Helpers](helpers.md)). Each question is a choice of four, by click or with the keys 1 to 4,
of three kinds: the name of a bare box, without its name, notes or tips (`name`); the box of a chord named (`find`); and
a chord of a key by its numeral, "In D major, which chord is IV?" (`key`), its four answers all of the quality the
numeral shows, so that only the root tells them apart. It asks of the chords you give, 2 to 24, all different by their
notes and their boxes, or C A G E D Am Em Dm when you give none, and of the keys `--key` gives, or C G D A E F major; a
minor key's seven are the natural minor's, as `canvas guitar circle` numbers them: i Am, ii° Bdim, III C, iv Dm, v Em,
VI F and VII G in A minor. `--ask` picks the kinds. A right answer is marked and the next question comes by itself after
0.8 s, or at once with Space or Enter; a wrong one shows the right answer and waits for Next, Space or Enter. After a
round, 10 questions or `--questions`, the board shows the score and what was missed, with Again, or Space or Enter,
which asks the missed more often, and Done. Both count from half a second after the score shows, so that a second
press meant for the last answer does not pass over it. A quiet Done under each question ends the quiz during a round.
