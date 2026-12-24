# Leviathan instrument boards on Linux

Use this fork's XY slider with a Leviathan build that includes
[the native instruments and Muse routing](https://github.com/JosiahAlanLee/Leviathan/pull/345).
Leviathan creates the boards, runs the audio engine and saves the settings.
For native CLAP windows, see the separate [editor board guide](editor-board.md).

## Start a session

Put both executables on your PATH. In one shell, set the path to an existing
Leviathan project and start both programs.

```sh
export CANVAS_SESSION=leviathan
export LEVIATHAN_CANVAS=1
export LEVIATHAN_CANVAS_PROJECT="/path/to/session.leviathan.json"
canvas start
leviathan-app
```

If you use a private socket, export the same CANVAS_SOCKET before starting
either program. Start playback in Leviathan. Save your project there before
quitting. The instrument boards are transient.

## Try one sustained voice

1. In Leviathan, choose FPGA on a PERC lane with notes. Select Carry fault
   folder and apply the settings. The lane board's X axis controls die stress
   and Y controls pulse width.
2. In the Muse panel, enable **Follow transport**. Leave square output at zero
   to hear the FPGA alone. The Muse board shows five rows of eight lamps.
3. On the FPGA board, set **LUT source** to ByteBus and **LUT input** to Muse 1.
   Listen across several beats. Switch back to Cartridge to compare fixed logic.
   Super NCO uses dedicated adders and does not respond to table writes.
4. For a filtered voice, choose the FPGA lane as another PERC lane's FOF
   exciter. Give that lane notes too. With full source blend, lower the FPGA
   fader to hear only the formants. The exciter tap is pre-fader.

## Three independent banks

The same Muse can drive all three pairs. Each FPGA board selects a bank on
the shared clock. The following example uses one-based lane numbers.

| FPGA lane | LUT input | FOF lane |
| --- | --- | --- |
| 4 | Muse 1 | 6 |
| 8 | Muse 2 | 2 |
| 5 | Muse 3 | 7 |

Direct bank selections bypass the global ByteBus selector. Choose **Routed bus**
to follow the rack instead. A later bank can stay dark for several beats while
the shift register fills. Check the corresponding lamp row during playback.
