# Native editor board on Linux

This example puts two X11 child windows beneath the controls of a dedicated Canvas board.
The host owns the CLAP instances, audio, editor event loop, recording and project files.
It requires a Leviathan build with native editor support, Python 3, xdotool, libX11,
a running X11 display and a project with effects on nodes 3 and 4.

```sh
python3 scripts/editor_board.py --canvas /path/to/canvas --host /path/to/leviathan-app /path/to/song.leviathan.json
```

The launcher passes X11 parent IDs in `LEV_EDITOR_3` and `LEV_EDITOR_4`.
The host reads the `editors` board in session `leviathan` on the private
`CANVAS_SOCKET`. Its state contains booleans `record`, `learn` and `play`
(automation playback), plus `macro` from 0 to 100.

Start playback in the host. With recording off, set one or more knobs to their starting
values, enable **Learn macro**, move them to their end values and disable learning.
Try **Colour**. For an inverted range move a knob down during learning.
Enable **Record editor movements** to capture knob or macro changes during playback.
Disarm before looping, save in the host and quit the host first.

Keep the board visible at 1360 × 865 and normal scaling. The fixed slots fit
Airwindows Consolidated (600 × 600) and CHOW Tape Model (720 × 620).
Switching boards, scrolling or resizing does not reposition the slots.
Closing Canvas first destroys the editor parents. No plugins or sessions are included.
