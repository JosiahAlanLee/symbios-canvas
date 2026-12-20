# Slides

Read the [quick start](README.md) first.

`canvas slides talk --file talk.md --show` makes a deck of a Markdown file: a board whose pages turn by key and by
button. Lines of `---` part the pages, as Marp and pandoc read a deck; a file without them, such as a plan or a README,
gets a page at each `#` and `##` heading, and one `---` anywhere cuts the whole file at its rules, which the answer's
`cut` tells you. A line `. . .` is a pause: what follows it on the page shows at the next build step, fading in. A
paragraph that is only an image, `![alt](figure.png)`, becomes an image item, its path read beside the Markdown file.
The person steps with the arrow keys, Space, PageUp and PageDown, Home and End, or with the Back and Next buttons above
the page; a page slides in, and Back at a page's start goes to the page before, fully built.

The person's place is one value of the board's state, `slide`: the page's index from 0, plus 1/64 for each build step
shown. `canvas state get talk` reads it, and `canvas state set talk slide=4` sends the person to the fifth page, at its
start. To change a page while the person looks at it, edit the file and run the command again: the pages that changed
change, and the person stays on the same page and build. The answer's `pages` gives each page's heading, its builds and
its item ids, for a `board patch` of one item. At most 200 pages, 32 builds a page, 200 builds in all and 32 pages with
builds.

The full view shows a board alone in the canvas's window, without the tab bar and the notes panel: the person presses
F5, or the Full view button at the right of the tab bar, and leaves with Escape or F5; `canvas board show talk --full`
starts it for them, and `--no-full` ends it. A deck's page is laid out at 1280 by 720 points, or the `--size` you give
`canvas slides`, and scaled to fit the window, letterboxed, so that its words grow with the screen: a smaller size makes
them larger. While it is fitted the zoom keys do nothing, and the person's own zoom comes back as they leave. F6 opens
the board's notes beside the page, in either view. `canvas status` names the board the full view shows in `window.full`.
A board without a sized page shows whole, at the person's zoom. F5 and F6 are the canvas's own keys, so a board's `keys`
cannot bind them, nor Ctrl+V, with which the person hands you what their clipboard holds, nor Ctrl+C and Ctrl+X, with
which they copy and cut the words they marked.

`canvas export talk --pages --out talk --pdf talk.pdf` takes each page of the deck as the full view shows it, alone,
fitted and fully built, to `talk/page-001.png` on, at 1920 by 1080 pixels or the `--size` you give, and puts them
together in `talk.pdf`, a page a picture. The person's place does not move, and the window shows what it showed.
`canvas snapshot talk --out page.png --full --state slide=2` draws one page as the full view would show it: the third,
at its start.
