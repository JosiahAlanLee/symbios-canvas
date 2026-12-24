#!/usr/bin/env python3
"""Launch a dedicated Canvas board with two X11 slots for a local audio host."""

import argparse
import ctypes as c
import json
import os
from pathlib import Path
import socket
import struct
import subprocess as sp
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--canvas", default="canvas", help="Canvas CLI executable")
parser.add_argument("--host", required=True, help="Leviathan executable with editor support")
parser.add_argument("project", type=Path)
args = parser.parse_args()
cli = args.canvas
project = args.project.resolve(strict=True)
work = tempfile.TemporaryDirectory(dir=os.environ["XDG_RUNTIME_DIR"])
runtime = Path(work.name) / "rack.sock"
os.environ.update(
    LEVIATHAN_CANVAS="1",
    LEVIATHAN_CANVAS_PROJECT=str(project),
    CANVAS_SESSION="leviathan",
    CANVAS_SOCKET=str(runtime),
)
canvas_env = dict(os.environ, XDG_DATA_HOME=work.name + "/data", XDG_STATE_HOME=work.name + "/state")


def call(command, **kw):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(5)
        s.connect(str(runtime))
        pid = struct.unpack(
            "3i", s.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
        )[0]
        s.sendall(
            json.dumps(
                dict(
                    protocol=1,
                    session="leviathan",
                    request=dict(command=command, board="editors", **kw),
                )
            ).encode()
            + b"\n"
        )
        r = json.loads(s.makefile().readline())
        if not r["ok"]:
            raise RuntimeError(r)
        return pid, r["result"]


def item(id, kind, **kw):
    return dict(id=id, content=dict(kind=kind, **kw))


def xd(*args):
    return sp.check_output(["xdotool", *map(str, args)], text=True).strip()


sp.run([cli, "start"], env=canvas_env, check=True)
app = None
try:
    pid, _ = call(
        "board_apply",
        title="Leviathan    /    Native rack",
        transient=True,
        reset_state=True,
        show=True,
        state=dict(record=False, macro=50, learn=False, play=True),
        items=[
            item(
                "title",
                "markdown",
                markdown="## Leviathan     /     Native effects",
            ),
            item("record", "toggle", value="record", label="Record editor movements"),
            item(
                "learn",
                "toggle",
                value="learn",
                label="Learn macro   /   move knobs from low to high, then turn off",
            ),
            item(
                "macro",
                "slider",
                value="macro",
                label="Colour",
                min=0,
                max=100,
                step=0.1,
            ),
        ],
    )
    print("Canvas pid", pid)
    for _ in range(70):
        try:
            win = int(
                xd(
                    "search", "--onlyvisible", "--pid", pid, "--name", "symbios-canvas"
                ).splitlines()[0]
            )
            break
        except (IndexError, sp.CalledProcessError):
            time.sleep(0.1)
    else:
        raise RuntimeError("Canvas window missing")
    xd("windowsize", win, 1360, 865)
    X = c.CDLL("libX11.so.6")
    X.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(X.XOpenDisplay(None))
    if not d.value:
        raise RuntimeError("Cannot open X11 display")
    X.XCreateSimpleWindow.restype = c.c_ulong
    X.XCreateSimpleWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint, c.c_uint, c.c_ulong, c.c_ulong]
    slots = []
    for node, x in [(3, 12), (4, 624)]:
        slot = X.XCreateSimpleWindow(
            d, win, x, 220, 600 if node == 3 else 720, 620, 0, 0, 0x171A21
        )
        X.XMapWindow(d, slot)
        slots.append(slot)
        os.environ["LEV_EDITOR_" + str(node)] = str(slot)
    X.XSync(d, 0)
    app = sp.Popen([args.host])
    # Remapping exposes the Airwindows editor after its first paint.
    time.sleep(3)
    for slot in slots:
        X.XUnmapWindow(d, slot)
        X.XMapWindow(d, slot)
    X.XSync(d, 0)
    raise SystemExit(app.wait())
finally:
    if app and app.poll() is None:
        app.terminate()
        app.wait()
    sp.run([cli, "stop"], env=canvas_env)
    work.cleanup()
