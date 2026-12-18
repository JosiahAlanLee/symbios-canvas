# Craft: what helps a person see something

A living page. When a board helped, or did not, add what you learned: one rule, why, and the board and the date it
came from. Each board offers the person a pair, Helpful and Not helpful, at the right of the tab bar; a press reaches
the board's agent as a `rating` event, and what they press feeds this page.

## Rules

- **Say what to look at.** A board that does not say what matters makes the person search for it. Say it first, in
  the title or a caption: "the left ear is no longer hidden behind the cards", not "hair renders".
- **Before | after under one camera.** Two pictures to compare share the camera, the light, the size and the crop,
  and stand side by side in one row: `{"row": [{"item": "before"}, {"item": "after"}]}`. A difference in framing
  reads as a difference in the thing.
- **The lines, not the file.** Code on a board is read, not searched: show the function in question with
  `canvas code --lines`, mark the lines you talk about with `--mark`, and show a change as `canvas diff` with its
  context rather than as two whole files.
- **Draw what has a shape.** A chord, a key, a layout or a state machine reads at a glance as a drawing and slowly as
  a table or a paragraph. Give each part the person may pick an `id`, so that their click names it, and a `tip` for
  what does not fit on it; put labels beside filled areas rather than on them, where they read in both themes.
- **One question per board.** A board that asks one thing gets an answer; one that asks five gets an answer to the
  question the person happened to read.
- **Say it in the chat, show it on a board.** A chat line is read as something said: keep it to what you would say
  aloud, and put what is to be looked at, a plot, a table, a diff, on a board, which the line names.
- **Look before you show.** Snapshot the board and read the picture before you tell the person it is there. What
  you would have to explain away, fix first.

## Notes

Add one as `- YYYY-MM-DD, board <id>: what happened, and the rule it supports or the new rule it asks for.`

- 2026-12-11, board `compare` (the first board of an agent new to the canvas, canvas #6): the two screenshots it was
  given differed in size and subject, so they showed at two sizes, and the board could only say in words that they
  were not comparable. Supports "Before | after under one camera": when the pictures cannot share the size and the
  crop, make them share it before showing them, and when they show different things, say so first.
- 2026-12-18, board `milestones` (the owner's progress board, session `hub`): rated helpful at revision 49. It draws
  each milestone as a bar of its closed issues out of all, and under it a line for each issue in work, saying what
  runs or waits, coloured by whose turn it is (the agent's, the person's, or queued), applied again at each step.
  Supports "Draw what has a shape": the state of the work reads at a glance, and so does what waits on the person.
