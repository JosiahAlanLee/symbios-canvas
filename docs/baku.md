# Baku review in Canvas

Install the Python 3 command from the fork. It uses the local Canvas CLI and Baku's GLB exporter. Tested with ba 0.7.5 on Linux.

```sh
mkdir -p -m 700 ~/.config/symbios-canvas/kit
install -m 700 scripts/canvas-baku ~/.config/symbios-canvas/kit/canvas-baku
export PATH="$HOME/.local/bin:$PATH"
export CANVAS_SESSION=baku
```

Use a distinct Baku session per asset. For an existing warm session, start at the push command. Opening a file again replaces live edits.

```sh
ba --session limestone session.open --path "$PWD/Spalls224.blend"
canvas baku push limestone --image ribs.jpg --label 'Initial shapes' --show
canvas baku feedback limestone
canvas baku run limestone refine.js --image updated.jpg --label 'Chipped edges'
canvas baku feedback limestone --since 0
```

Each run executes the named Psychoscript file with its parent as the filesystem root, exports the scene to a temporary GLB and applies a board revision. Use trusted scripts. If export or publication fails after a successful edit, retry with push. A push alone does no scripting. Pass the optional still again each time to include it. Supply a new game capture when it changes. A GLB cannot carry Godot shaders.

The board name is baku- followed by the session name. Use --show only when bringing it to the front. Drag to orbit, Shift-drag to pan, Ctrl-wheel to zoom. Click a surface to send a pick or add a pinned note. Write feedback and press a button to send it. Keep signals a preference. Save the chosen scene separately in Baku.

Check feedback between iterations and pass the returned next cursor as --since on the next check. The event's what contains the tag printed at publication. Check dropped for missed events. Read pinned notes even across sessions. No daemon polls for edits and no action runs code from feedback. Direct ba edits require a push.
