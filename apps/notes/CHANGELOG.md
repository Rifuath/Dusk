# Notes changelog

Notes has its own version, apart from Dusk's (`dusk-notes --version`). Newest first.

| Version | What changed |
|---|---|
| 1.14.5 | Moving a note to the bin and back is now shared with Dusk’s Storage; nothing changes in how it works |
| 1.14.4 | “Claude couldn't finish” has the sound for things that are wrong (Dusk 0.97.0) |
| 1.14.3 | Its notification and help text name Super+N, the new key that shows Notes (was Super+Y) |
| 1.14.2 | Moving the mouse redraws the window only when the pointer moves onto another tab, row, button or grid cell (it redrew everything on every move: about 12% CPU, and more for Xorg) |
| 1.14.1 | A full stop ends the line only once its paragraph has 200 words (typed, pasted, or old text as a note opens), and the count starts again after it; each list item counts on its own. The margin still breaks lines as before |
| 1.14.0 | Notes opens the note you had open last (in a study session, today's note as before) |
| 1.13.0 | `:table` with no size opens a grid: h j k l (or the pointer) pick up to 8 columns and 8 rows, Enter or a click puts the table in; `:table 4x3` still works |
| 1.12.0 | `:image` picks a picture in the file picker and puts it under the cursor, copied next to the note ("name 2" when the name is taken) |
| 1.11.0 | Links between notes: type `[[` and the list finds the note (Enter or a click writes `[[Its name]]`, Esc doesn't); Enter or `gx` on a `[[link]]` opens that note (the nearest one when several share the name) |
| 1.10.0 | List items show a bullet `•` instead of their `-`, `*` or `+` (the mark is back while the cursor is on the line) |
| 1.9.0 | The mind map opens fully folded: the main branches show, `z` opens one level at a time, `Z` opens them all |
| 1.8.4 | Long lines break after a sentence (or at the margin) for pasted text too, and for a note's old lines as it opens, saved after (one `u` brings them back). Headings, tables, code, formulas and the words of a link or of bold text are never broken |
| 1.8.3 | Typing goes on to the next line only where the drawn line reaches the margin: the `**` and `*` around bold and italic words, hidden once you leave the line, no longer count |
| 1.8.2 | Narrower margins: 8% each side in full screen (was 15%), 32 px in a window (was 64) |
| 1.8.1 | No more line numbers: the gutter, its line and `:set nu/rnu/nonu` are gone, so the text starts at the margin |
| 1.8.0 | Mind map: taking a branch out needs `x` twice; the first says what goes, with how many branches are under it, and any other key lets it be (`u` still brings it back) |
| 1.7.0 | Line numbers in their own gutter, apart from the text by a thin line, the cursor's line marked; the text uses the window's width with margins that grow in full screen, and typing breaks lines where they'd wrap on screen |
| 1.6.0 | The `**` and `*` around bold and italic words hide until the cursor is on the line, like a heading's `#`s |
| 1.5.0 | Line numbers, relative by default (`:set nu`, `:set rnu`, `:set nonu`, kept for next time); `%` goes to the matching bracket (also `d%`, `y%`); `*` and `#` find the word under the cursor; `dF`/`dT` keep the character under the cursor, like vim |
| 1.4.0 | Mind maps fold: `z` folds the lit branch (it shows how many it hides, `+4`) or opens it, `Z` folds every main branch or opens them all; adding a branch under a folded one opens it |
| 1.3.0 | Long lines go on to the next while you type: a sentence's end past half the text column (36 characters), or any word past all of it (72); lists carry on under their text, quotes stay quotes; headings, tables, formulas and code are left alone |
| 1.2.0 | Caps Lock left on no longer changes the keys: `j` stays `j` in Normal and the list; it still types capitals in Insert, `:`, `/` and names |
| 1.1.2 | Notes no longer closes on a note with a digit next to a wide character like `…` (it looked like big notes crashed it) |
| 1.1.1 | Esc in Normal hides Notes when the list is hidden |
| 1.1.0 | Headings hide their `#`s until the cursor is on the line; folders in Normal (`f` in the list, then `n` adds notes to the lit one); `:q` hides Notes when the list is hidden (it did nothing) |
| 1.0.0 | Its own place (`apps/notes`) and version; select with the mouse and copy with Ctrl+C or `y`; tables (Tab, Enter, `:table`); tick boxes you can click (`:todo`); LaTeX formulas (`$…$`, `$$…$$`); a note as a mind map (`gm`) |
