# Contexts, sessions and Notes

[← The Dusk manual](README.md)

## Contexts and sessions

For classes, meetings, anything you come back to every week. **Super+X** (or the context at
the left of the bar) opens the menu.

- **Normal** is no session: your usual folders, nothing moved. The bar says “Normal” (with
  the next class today, peach when it's on now); choosing Normal in the menu ends a session.
  While a timer, a transfer or an install runs, the same place on the bar shows that instead
  ([Now](popups.md#now)); right-click it for this menu. A running session stays, by its name,
  with the timer beside it.
- A **context** is a part of your life: *College*, *Work*. Making one makes its folder,
  `~/Context/College`. A **session** is something inside it you start again and again:
  *Mathematics*, *Physics*, a folder inside the context's:

  ```
  ~/Context/College/                 .context (its settings)
  ~/Context/College/Mathematics/     .session
  ~/Context/College/Mathematics/09_Dec_2026/
      lecture.pdf  diagram.png  …  Screenshots/  09_Dec_2026 - Mathematics.pdf
  ```
- **Starting a session** makes today's folder (the same one again if you start it twice in a
  day); your workspaces stay as they are. The bar shows it (“College › Mathematics · 42 min”).
- **Downloads:** your folders stay as they are. While a session runs, each download moves into
  today's folder the moment it finishes, and so does anything new saved into your home,
  Desktop, Documents, Pictures, Videos or Music (a browser's “Save image as”, wherever its
  dialog was), straight into the day's folder (a browser's unfinished
  `.part` / `.crdownload` is left alone until it's done). Only files made during the session move: a name that was
  already there when it started stays, even if you edit it now. Only loose files at the top
  of those folders move, never folders, and nothing in `~/Dev` or `~/Context` ever does. Nothing moves back
  at the end. The bar does the moving, so it needs to be running.
- **Screenshots** (the usual keys) go to the day's `Screenshots/`, named
  “Mathematics - 09_Dec_2026 - 10-42-15.png”, still copied to the clipboard; other tools'
  screenshots in `~/Pictures/Screenshots` move there too. Turn on *Name screenshots* and
  you're asked for a name after each one (Esc keeps the time).
- **Ending it** (the menu, Normal, or the reminder at its end time) makes one PDF of the day's
  screenshots in the order you took them and tells you what you saved (“4 downloads, 12
  screenshots saved”). Starting another session ends the running one first. A session still
  running when you log in (the laptop went off mid-class) is ended then.
- **Schedules** are picked, not typed: Enter on a session's *Schedule* opens the picker.
  Each class time is a card, with its days (`M T W T F S S`) and its hours.
  - Days: `h` `l` move along them, Space turns one on or off, and `1`–`7` toggle a day by
    number. `w` sets weekdays, `a` every day, `e` the weekend.
  - Hours: `j` `k` go to *from* and *to*. `h` `l` change a time by 15 minutes and `H` `L` by
    an hour, or type it (`930` is 9:30, `1415` is 14:15). Moving the start keeps the class's
    length.
  - Other times: `n` adds one (Friday afternoons too, say), `x` removes one. Esc goes back to
    the form, and Ctrl+S saves.
  - The mouse works too: click a day, scroll on a time.

  Five minutes before a class a notification asks to start it (one click); at its end,
  “End Mathematics?”. *This week* lists them all; inside a
  context the class that's on now is listed first.
- **Settings** (`e` on a context or session, or right-click): the name (renames the folder),
  the icon in the bar, the schedule, screenshot names, the PDF, moving downloads, screenshots
  into the session, reminders. A session leaves a setting on “Context's” to
  follow its context.
- **Removing** (`x`): *Move to the archive* (to `~/Context/.archive`, nothing lost) or
  *Delete for good* (press twice). The running session can't be removed; end it first.

Keys: `j` `k` move · Enter or `l` open / start · `h` back · `n` new · `e` edit · `x` remove ·
`w` this week · `1`–`9` · Esc / `q`. While a session runs its card is at the top, with the time
left (or how long it's been) and buttons for today's folder, switching and ending: `⏎` or `e`
ends it, `o` opens the folder, `s` switches, `n` opens today's notes, `c` asks Claude to sum it
up. Below are your contexts and the next classes of the week. In the forms: `j` `k` move, Enter or `i` to type (`c` clears
first), `h` `l` change a switch or choice, Ctrl+V pastes, Ctrl+S saves.

From a terminal or another key: `dusk-pick ctx --mode start --cmd "College/Mathematics"`,
`dusk-pick ctx --mode end`.

## Notes

**Super+N** opens Notes. While a session runs, it opens on today's note for that class
(`~/Context/College/Mathematics/09_Dec_2026/Notes.md`). `n` makes another note in that
day's folder (as many as you like). As a side panel, the list goes away once you pick a note. The
list has tabs (`h l`): the **class** (only while a session runs, with just its notes), **All**
(every note in a compact tree of folders, context › session; Enter opens or closes a folder), Tags and Coming up. In
Normal, notes go to `~/Context/Notes`. They're plain Markdown files: they stay with the
class's files, and any editor can open them.

Super+N again hides it, like the dropdown terminal, and the next press brings it back as you
left it. If the session changed while it was hidden, it goes with it: the new class and
today's note for it, or every note once the session ended. Settings › Notes chooses how it shows: a **window** in the middle, or a
**panel down the left or right side** (with its width). **Background opacity** lets what's behind show
through (the text stays solid; it needs the compositor). **Tab** (or Ctrl+B) hides the list for
more room to write, and shows it again. Notes remembers this, and as a side panel it starts with
the list hidden.

- **The list** (left): newest first. `j k` move, `h l` go through the tabs, Enter opens.
  `a` switches between the class and All. `/` searches titles and text. `t` lists the **#tags**, and Enter on one shows
  its notes. Backspace takes the tag away once the search letters are gone (a click on the
  tag does too). `x` deletes the lit note, and so does `:delete` in the editor. It
  goes to the bin (Trash in the file manager), and `u` brings it back. `d` shows what's **coming up**: every date written in any note (`2026-12-20`,
  `20 Dec 2026`, `Dec 20, 2026`), soonest first. Enter opens the note at that line.
- **The editor** (right) has vim keys:
  - Moving: `h j k l`, `w b e`, `0 ^ $`, `gg G`, `{ }`, `f t ; ,`, counts, `Ctrl+D/U`.
  - Changing: `i a I A o O`, `x r ~ J`, `d c y` with a motion or `iw aw` (`dd cc yy`),
    `D C Y s S`, `> <`, `p P`, `u` and `Ctrl+R`.
  - Selecting and searching: `v V`, `/ ? n N`.
  - Copying: select with `v` or `V`, or drag with the mouse, then Ctrl+C or `y`. It's on the
    clipboard for every app.
  - Lists carry on when you press Enter.
  - **Tick boxes:** `- [ ] task` shows a box. Click it, or press Enter on the line, to tick it.
    `:todo` makes the line a task, or plain again.
  - **Tables:** `:table` puts in an empty one (`:table 4x3` for 4 columns and 3 rows), or type
    `| Name | Marks |` and press Enter. While typing in one, Tab goes to the next cell (and
    makes a row after the last), Enter starts a row, and Enter on an empty last row leaves the
    table. `:table` inside one lines it up. `:--`, `:-:` and `--:` under a header align its column.
  - **Formulas** are LaTeX: `$x^2$` in the text, `$$ … $$` on lines of their own. Nothing to
    install. One that can't be read stays as you wrote it, in red.
  - Tables and formulas are drawn until the cursor is in them; then you see what you wrote
    (and a `$$` formula under it as you type).
  - Markdown is styled as you type: headings, **bold**, *italic*, `code`, links, #tags and
    dates. A picture line (`![name](file.png)`) shows the picture under it.
  - **Ctrl+V** pastes a copied picture into the note (saved next to it), and `:shots` adds
    today's screenshots. `gx` opens the link or file under the cursor.
  - It saves by itself: when you leave insert mode, and after two quiet seconds of typing.
    `:w` and Ctrl+S also save. `Tab` shows the list and goes to it; `Tab` in the list hides it
    again and goes back to writing.
- **Mind map:** `gm` in the editor (or `:map`, or `m` in the list) shows the note as a map: the
  title in the middle, headings and list items as its branches. It's the same note, so changing
  one changes the other, and text that isn't a heading or a list stays only in the note.
  - `h j k l` move, `g` goes to the middle, Enter opens the branch's line, Esc goes back.
  - Tab adds a branch under the lit one, `o` one next to it, `i` renames, `x` takes it out with
    what's under it, `u` brings it back, Space ticks a task.
  - `+` `-` `0` change the size; drag or scroll to look around. A click lights a branch, and a
    second click opens its line.
- **Revise** (flashcards): `R` in the list goes through the questions in your notes, as
  cards. It revises what the list shows: the class tab, the folder lit in All, or every note
  (`:revise` in the editor does it too). You see the question; Space turns the card over; then
  `l` (or `y`, or a click) if you knew it, `h` (or `n`) if not. A card you knew comes back
  later each time (tomorrow, in 3, 7, 14 and 30 days, then every 60); one you missed comes back
  once more at the end of the round, and again tomorrow. `e` opens the note at the card, to fix
  it. The list shows how many are waiting (`R revise (7)`). Cards are written like this:
  - Claude's questions in its notes: `- [ ] question`, with `  - Answer: …` on the next line.
  - Your own: `Q: question` with `A: answer` on the next line, or `question :: answer` on one.
- **Claude** uses the Claude Code you already have (`claude`; your subscription, no key). It
  works in the class's folder: it reads the PDFs, pictures, screenshots, subtitle files
  (`.srt`, `.vtt`) and the links in your notes, then writes **Claude.md** next to them. That
  note has a summary, key points, the important dates (exams, deadlines), revision questions
  with answers, and #tags. It may only read and write files, and it changes nothing but its
  own note.
  - `:sum` (or `c` in the list) sums up the note's class day.
  - `:course` writes an overview of the whole course: topics so far, dates, a revision plan
    and harder questions.
  - `:overview` (or `O`) writes `~/Context/Notes/Overview.md`, across every context: what's
    coming up and this week's plan.
  - `:ask when is the midterm?` answers from the course's files and adds the answer to its
    Claude.md.
  - `:stop` stops it.
  - The dates Claude finds show under *coming up* with yours.
  - From the session menu (**Super+X**), *Ask Claude to sum it up* does the same without
    opening Notes: `dusk-notes --claude day|course|all [folder]`.
  - Videos aren't read yet. Give it a subtitle file or a transcript instead.
  - While it works, a card shows each step (*Reading Notes.md*, *Opening example.org*,
    *Writing Claude.md*) and the time so far, and you can keep writing. From the session menu,
    one notification follows along, and the menu's Claude row shows
    the step it's on and the time (then *Claude's notes are ready*, Enter opens them).
    Notes shows the same card if you open it meanwhile.
  - **Settings › Panels & alerts › Notes and Claude**:
    - turn Claude off;
    - install Claude Code on a machine that doesn't have it, then *Sign in* once;
    - say where `claude` is;
    - pick the model (Haiku is quickest and uses the least of your plan).

    Without it, Notes is just notes: the Claude keys and the menu row go away.
