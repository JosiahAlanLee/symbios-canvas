# Sound

Read the [quick start](README.md) first.

A board can play sound. A `sound` item plays a WAV or an OGG Vorbis, `canvas item put lesson tune --kind sound --file
tune.ogg`, or a tone the canvas makes from a few numbers, `{"kind": "sound", "tone": {"shape": "sine", "hz": 440,
"secs": 2}, "label": "A, 440 Hz"}`, where `square` and `triangle` are the other shapes, and `click`, a short tick, needs
neither number. It shows a button that plays and stops it, its label and its length; `loop` repeats it, and `volume`,
from 0 to 1, sets how loud it is, also while it plays. Any action list plays one, `{"sound": "tune", "transport":
"play"}`, or `stop` or `toggle`, from a button, a link, a key, a `when` or a clock's cue; a play while it sounds starts
it again. `{"sounding": "tune"}` is true while it plays, for a button's live label. A new title or label leaves a
playing sound playing; a new file, tone or `loop` stops it. A sound item that anything of the board still names cannot
be taken away: take the names away first.

Nothing sounds on a board until the person allows sound there (the owner's decision of 2026-12-12), by a press of their
own: the sound's button, a button, a link or a key of the board whose actions play a sound, or "Allow sound here", which
the board shows under its title, and the full view at its top, once something tried to play. A play before that is not
heard, and is not kept for later. Once allowed, sound stays allowed on that board until the canvas ends. A `when` never
allows sound, even one the person's own change set off, and neither do a clock's cue, your `state_set` or any request of
yours: so put the sound action in the `do` of the button the person presses, not in a `when` it sets off, and tell the
person what they will hear, "press Play to hear the A". `canvas board get` says in `sound` whether sound is allowed
there and which items sound, and `canvas status` whether the sound device is open. The person can allow sound on every
board in their own settings file, `~/.config/symbios-canvas/settings.json`, with `{"sound": "allowed"}`: that file is
theirs, and you never write or change it.

The canvas opens the sound device when a sound first plays, which takes up to a tenth of a second, and closes it after a
quiet minute, so an idle canvas holds no stream. A canvas started for tests opens none: its sounds keep their time in
silence. A sound is at most a day long, and its file at most 256 MiB. A sound that plays holds its whole file in memory,
so prefer an OGG to a long WAV. A clock's cue that plays a sound is placed on the device a quarter second ahead, at its
beat's own sample, so that it sounds on the beat whatever the frames do, with the window minimized too; a pause, a seek
or a new tempo takes back what was placed past it. Any other play, a press's, a key's, a `when`'s or yours, starts in
the frame it runs. The protocol page's "Sound" has every field and limit.

**Synth patches.** A sound may be a note of a symbios-audio patch, which the canvas bakes for you: `{"kind": "sound",
"synth": {"file": "pad.json", "note": "pitch", "secs": 0.5, "release": 0.3}, "label": "Pad"}` in a document, where the
command line reads the patch, the JSON symbios-audio writes, into `patch`, at most 64 KiB. `note` is a MIDI note number,
60 for the patch's own pitch and 72 an octave up; `secs` how long it is held, 1 when not given, up to 30; `release` how
long it rings after, 0 to 10; and `velocity`, 0 to 1. Each may name a number of the board's state: a slider of `pitch`
retunes it, and a change bakes the note again in the background, while a note that plays goes on as it was baked. A play
takes the note as its values stand when it plays, and waits for the bake if it is not done, sounding late by that much;
a clock's cue, placed a quarter second ahead, takes them as they stand then. Its button shows the length its values
give. The patch is read as you put it, and one that is no graph to bake is refused; a node kind the crate does not know
bakes as silence. Consent is the same as for any sound. A canvas built without its `audio` feature refuses a synth, and
`canvas kinds` says so in `lacks`.

**Chimes.** The person can have the canvas chime when you make a board (two notes), bring one to them, with `board show`
or a `--show` (three), or say a line in a chat (one). Each kind is off until they turn it on in the window's Chimes
menu, which keeps their choice in their settings file: the canvas writes it only from that menu, and you never do. A
chime plays only for your requests, never while the person types in the canvas, never for the board in front of the
window they are working in, and at most once in two seconds, so ten boards at once make one. `canvas status` says in
`sound.chimes` which kinds are on and how many played. Make a board, show one or say a line when it matters to the
person, never to be heard.
