# Launcher and popups

[← The Dusk manual](README.md)

## Launcher extras, clipboard, emoji, windows

Each popup belongs to a part of the bar and always opens there, whether you use its key or the
mouse. That pill stays lit, with a line under it, until the popup closes:

| Group | On the bar | Popups |
|---|---|---|
| Start | the logo | apps, clipboard, emoji, shortcuts (in the middle of the screen) |
| Today | the pill at the left | now, contexts, the shelf, your day |
| Computer | CPU, memory and disk | system, storage |
| Controls | Wi-Fi to battery | quick settings, sound, LocalSend, passwords |
| Time | the clock | calendar, notifications |

The line on top of a popup names the others in its group: `Ctrl+L` goes to the next, `Ctrl+H` to the
one before, or click a name. The next one opens in the same spot. (A narrow popup shows the others as
icons.) The Controls popups have no such line: each stands by itself, at the same spot.

**One key for all of them:** `mod+slash` shows every popup by group with a letter: press it (`s` for
storage, `c` for the calendar), or `/` and a few letters of the name. The line at the bottom says the
popup's own key for the next time. `Tab` shows every keyboard shortcut instead.

Move a pill to another side of the bar and its popups go with it. The window switcher, packages,
updates, the apps in the background, screenshot, the eyedropper and power stand alone.

- **The launcher uses vim keys.** It opens in **normal** mode:
  - `j` / `k` move, `g` / `G` jump to the first or last app, and `Ctrl+d` / `Ctrl+u` move half a page.
  - Enter (or `l` / `o`) opens the app.
  - `n` opens it **on the NVIDIA card** (through `prime-run`; right-click works too). When the card
    is turned off, the launcher says so instead.
  - A search finds Dusk's own popups too ("clip", "storage", "timer"), with the key that opens them
    directly the next time.
  - `/` starts a new search, and `i` goes back into the current one.
  - `q` or Esc closes it. With a search still active, Esc clears the search instead.
  - **Tabs:** `Tab` switches between **All** and **Starred** (and **Hidden**, once you've hidden
    something); a click on a tab works too. It opens on the tab you used last.
  - `s` stars the app (or click the outline star on the lit row): a yellow star shows on it
    everywhere, and it's in the Starred tab. `s` again unstars it.
  - `x` hides an app you never use (it leaves the list and the search). It's kept in the
    Hidden tab, where `x` brings it back.
  - A search looks through every app you haven't hidden, whichever tab you're on (from the
    Hidden tab, through the hidden ones).

  In **search** mode, typing filters the list and highlights the letters that matched.
  `Ctrl+n` / `Ctrl+p` (or the arrows) move, Enter opens, and `Ctrl+Enter` opens on the NVIDIA
  card. If nothing matches, Enter runs what you typed as a command. Esc goes back to normal
  mode and keeps the results. The mode line at the bottom shows which mode you're in.
- **Calculator in the launcher:** type `12*7`, `(3+4)^2/7`, `sqrt(2)`, `15% of 80`, or a
  conversion like `5 km to mi`, `100f in c`, `2 gib to mb`, `90 min to h`. The answer is the
  first row; Enter copies it.
- **Clipboard history** (`mod+Shift+v`): the last 50 things you copied, text and images, newest
  first, as cards (with a thumbnail for images and how long ago you copied it), and the
  highlighted one in full on the right. `j k` move, `Ctrl+d` / `Ctrl+u` half a page, `g` / `G`
  first and last; Enter or Space copies it back. `x`, `dd` or Delete forgets one and `u` brings it back. `/` searches
  (every word must match; "image" finds pictures); Enter keeps the results, Esc clears. `q` or
  Esc closes. Stored only for you in `~/.cache/dusk/clip`; copies that password managers mark as
  secret are never kept. Turn it off in Settings → Night & power.
- **Notification history** (`mod+g` when no notification is on screen, or the bell in the bar's clock): every notification, including the ones Do-not-disturb
  kept quiet (marked *missed*), grouped by app with the newest app first, in one list as big as
  the Calendar. The lit one opens in its place: a message shows its whole text, a screenshot the
  picture, and files you received are cards in one row (`h l` or the wheel slide it, a click opens
  that file). One with nothing more to show stays a row. `j k` move, `Ctrl+d` / `Ctrl+u` half a
  page, `g` / `G` first and last. The button says what Enter or Space does: **Open the folder**,
  **Open the picture**, **Go to** the app that sent it, or **Copy the text** when it has no window;
  `y` always copies. A click opens a row, a second one does the same as Enter. A transfer is one
  row, and an offer you didn't answer stays as *missed*. `x`, `dd` or Delete dismisses one (`u` brings it back), `D` twice clears them all. `/` searches; Enter keeps
  the results, Esc clears. `q` or Esc closes. The last 200 are kept in `~/.cache/dusk/notes`;
  apps can opt out of history by marking a notification transient. Turn it off in Settings →
  Notifications & sharing.
- **Dropdown terminal** (`mod+grave`, the key above Tab): your terminal down the left side of
  the screen, full height and a third wide (or the right side, or across the top, and its size:
  Settings → Terminal). Press again to hide it; whatever runs in it keeps running, and it comes
  back on whichever workspace you're on. Works with kitty, alacritty, wezterm, xterm, urxvt
  and st.
- **System monitor** (`mod+m`, or click CPU or memory on the bar, which opens it on that one):
  four tiles, CPU, memory, graphics and network, each with its last minute. The chosen one
  (`1`–`4`, `h` `l`, `Tab`) gets the big graph and its facts: every CPU thread, temperature,
  load and what the battery gives; cache, free memory and swap; drawing, video and the NVIDIA
  card (never woken to ask); down, up and since start-up. Under it is every app with what it
  uses of all four, sorted by the chosen one; `j` `k` move, and the lit app's part of the graph
  is filled in. The order is the average of 5 seconds, and it stands still for 3 seconds after
  you move. The line under the title says what's wrong ("Memory is nearly full: Firefox uses
  the most"), with the bar's limits (CPU 70 and 90 %, memory 80 and 90 %) and from 90 °C.
  `x` twice asks an app to quit and says how much memory that frees; if it's still there after
  3 seconds, `x` once more forces it (unsaved work in it is lost), Esc leaves it. The desktop's
  own programs can't be ended. Enter (or a second click) goes to the app's window, on whichever
  workspace it is; `/` finds an app by name; `b` opens btop. It measures only while open. Traffic over QUIC (much of a browser's video) can't
  be told apart per app without root: it's in "everything else".
- **Storage** (`mod+Shift+d`, or click the disk on the bar): three tabs, each
  with a list at the left and what's in the lit row at the right. The line at the top is the
  disk: the system, your files, and what can go. **Clean** lists what can go, each with its
  size: build files, app caches, old package downloads, AUR build leftovers, unused
  packages, thumbnails, old temporary files, crash reports, system logs and the Trash; what has
  nothing in it is one line. `l` goes to the right side, where each project's test builds and
  release build, and each app's cache, has its own tick and says when it was last used; `h`
  goes back. Build folders are found by the mark cargo and other tools leave in them, wherever
  they are (not in hidden folders). Ticked to start with: what comes back by itself, test
  builds only when unused for 3 days and app caches for 15. `a` ticks the rest of it too.
  Release builds, unused packages, system logs and the Trash are only ticked by you. One button
  cleans the ticked ones (it asks first; the password ones share one prompt).
  **Space** walks your home folder like `ncdu`: folders biggest first with a bar for their
  share, `l` in, `h` out; at the right a map of the lit folder, each thing in it as big as its
  size (a folder that's more than half of it is shown by what's in it). A folder that grew by
  100 MB or more says so in peach, and since when: a week or two ago. Dusk only notes the sizes
  when you open Storage (two lists in `~/.local/state/dusk`), so the first time is a week after
  the first look. **Big files** lists
  everything of 50 MB or more, and above it the same file twice: files of 10 MB or more in your
  own folders (not hidden ones, build folders or `node_modules`) that are the same to the last
  byte, looked for when you open this tab. Of those the newest copy goes unless you pick another
  with `l`, and nothing moves if one of them changed since. On both,
  `x` moves the item to the Trash and `u` brings it back, and `o` shows it in the file manager;
  your home folder, `.config`, `.local` and your keys can't be thrown away from here. What's in
  the Trash still takes its space: `E` empties it (twice, for good). Files and folders under 1 MB are one line
  ("16 smaller"). Looking takes about half a second for half a million files.
- **Terminal** (Settings → Terminal): kitty's background opacity, and zsh with Dusk's prompt:
  the folder and git (branch, ahead / behind, staged, changed, new files) as coloured text, no
  filled blocks, no clock; the arrow turns red after a failed command. Two lines or one. Plus
  **fzf** (Ctrl+R history, Ctrl+T files, Alt+C folders, and Ctrl+Shift+F in kitty to search
  the scrollback and copy a line), grey suggestions from history, colours while typing, and
  vim keys. A live preview shows the result; missing packages install from the page.
- **Emoji** (`mod+period`): a grid of big emoji with category tabs, the ones you use most in
  "Frequently used" at the top. `h j k l` move, `Tab` / `Shift+Tab` jump between categories,
  `Ctrl+d` / `Ctrl+u` half a page, `g` / `G` first and last; Enter or Space copies it. `/`
  searches by name (every word must match); Enter keeps the results so you can move through
  them, Esc clears. `q` or Esc closes. Skin-tone variants are left out to keep the grid tidy.
- **Window switcher** (`mod+Tab`, and `Alt+Tab` when your mod key is Super): a strip of big app
  icons in the middle of the screen (the monitor your pointer is on), each with its workspace,
  and the chosen window's title underneath. The one you were just in is already chosen. Hold
  Alt and press Tab to move along (Shift+Tab goes back), let go to switch. `h j k l` and the
  arrows move too, Enter switches, Esc closes, and you can click a tile. A quick Alt+Tab tap
  switches straight back without drawing anything. Icons come from the windows themselves, so
  it opens instantly. Dusk Settings is listed like any window; the bar never is.

## Clock, calendar and weather

`mod+c` or a click on the bar's clock opens it at the top right; a click on the optional `nakaiy`
module opens it on its *Nakaiy* tab.

- **The time** with seconds, the date, the week number and how many days are left this year.
Under the time are three tabs; `Tab` or a click goes from one to the next. `dusk-pick clock hijri`
or `nakaiy` opens it there.

- **Calendar:** the month, with week numbers. Today is filled in the accent colour; the day you're on
  has a ring, and the lines under the month say what it is ("Sunday 13 December · in 3 days",
  "day 347 of 365"; "4 Rajab 1448", "Mula · day 4 of 13"). Under each date is its Hijri day
  (Umm al-Qura, 1979 to 2077), with the month's name where one starts. When the moon is
  announced a day off, move it in Settings → Notifications & sharing → *Hijri date*. The line under the days
  is the nakaiy they're in, one of the 27 spans of 13 or 14 days of the Maldivian year: yellow
  in Iruvai (the north-east monsoon), teal in Hulhangu (the south-west), and bright for the one
  you're on. A dot beside the month's name means you've moved away from this month;
  click the name to come back.
- **The weather**, under it: where, and how old it is (click it, or `r`, to fetch it again; "offline"
  in peach when it's the last one there was). Now: a picture of the sky, the temperature,
  what it's like, feels-like and today's high and low. Then wind, humidity, the chance of
  rain and the next sunrise or sunset; the next five 3-hour slots with their chance of rain;
  and three days, each with a bar for its range on a shared scale (a dot marks now on today's).
  The pictures are drawn by Dusk, not taken from the font. The place comes from
  `[panels] weather_location` (empty: worked out from your connection), `units` = `c` or `f`.
- **Hijri:** the Hijri month, a week a row, with the date each week starts on before it. Months
  and first and last days are Hijri ones here. Under it is **the moon** on the day you're on: how
  much of it is lit, when it's next full and new, and about when the next month starts; then the
  whole month round the Earth, seen from above the north pole with the sun at the left (sizes and
  distances aren't to scale). Dusk works the moon out itself, right to about an hour or two.
- **Nakaiy:** the 13 or 14 days of the nakaiy you're on, what it usually brings (from Maldivian
  almanacs, not a forecast), and its place among all 27, with a mark at today. `[` `]` go to the
  one before and after. Under it is **the wind**: the Earth over the Indian Ocean, its night where
  it really is at this time on that day, and the monsoon as arrows, more and longer the stronger it usually
  is. They drift slowly while the tab is open, and stand still in power saver. Dhivehi names are
  in Faruma if you have that font (Dusk doesn't bring it), else in Noto Sans Thaana.

| Key | Does |
|---|---|
| `h` `l` / ← → | a day back / forward |
| `j` `k` / ↓ ↑ | a week forward / back |
| `Tab`, `Shift+Tab` | the next tab / the one before |
| `[` `]`, `H` `L`, `u` `d`, PgUp PgDn, wheel | a month back / forward (on the Nakaiy tab, a nakaiy) |
| `K` `J` | a year back / forward |
| `g` `G` | first / last day of the month or nakaiy |
| `t`, `0`, Home | today |
| Enter, Space, `y`, a click on a day | copy that date (2026-12-13) |
| `r` | fetch the weather again |
| Esc, `q`, a click outside | close (*Settings › Comfort* can leave it open on a click outside) |

## Now

`mod+z` lists what's running and what's coming: timers, files on their way (LocalSend), the
package being installed, your reminders and today's classes. `i` (or a click on the field) adds
one, written like you'd say it:

| You write | You get |
|---|---|
| `tea in 5 min`, `laundry 1h30` | a timer |
| `call mum 6pm`, `dentist tomorrow 9:30`, `party 20 dec 8pm` | a reminder |
| `report friday` | a reminder at 9 that morning |
| `focus 25` | a timer with Do not disturb on until it ends |

`⏎` pauses a timer, ticks off a reminder or opens the rest; `e` edits a timer or reminder, `+`
gives more time, `x` stops it and `u` brings it back. On what rang, `1` `2` `3` (or the buttons on
its card) set it again: in 5 minutes, in 1 hour, or this time tomorrow.

- **On the bar**, the context (“Normal”) shows the most urgent one while something runs, with a
  ring for how far it is; the rest sit beside it as small chips. Timers share one pill and so do
  reminders: “4:12 Tea +2” is the one that ends first and two more. Click it for the
  list, right-click it for contexts. During a session its name stays, to the left of it. Reminders and classes appear five minutes before.
- **When it's time** there's a sound and a notification with Done and 5 more min, and the bar
  stays peach until you answer; its `snooze` button puts it off 5 minutes. The bar does the ringing, so it needs to be running; what came
  due while the computer was off rings when you log in.
- They're kept in `~/.local/share/dusk/now.json`.

## Your day

`mod+Shift+t` shows your screen time: the day as a strip in the colours of your contexts, then
the apps, each with a ring for how long beside the most used. `h` / `l` (or the wheel on the strip) go to the day before and after, `Tab` shows the
last 7 days, where `⏎` opens one.

- Time counts for the app you're in and the context whose session runs; without one it's
  “Normal”. It stops when the screen locks, the computer sleeps, or nothing was touched for five
  minutes (unless something plays).
- The bar does the counting. It keeps the app's name and the times, **never window titles**, in
  `~/.local/share/dusk/days`; nothing leaves the computer and days are deleted after 14.
- Turn it off in Settings → Notifications & sharing → *Screen time*; delete that folder to forget it all.

## The shelf

Files you're carrying from one place to another. Put them on it in any of these ways:

- drag them onto the bar and let go (the context at its left says “Drop to keep”);
- `dusk-pick shelf FILE…` from a terminal;
- `y` in Dusk's file picker, or `i` on the shelf itself.

The shelf only remembers where they are: **nothing moves until you say so**. `mod+Shift+f` opens
it: a grid with a picture of what has one (png, jpg, webp, gif) and an icon for the rest. The × on
the tile under the pointer takes off that one. `h` `j` `k` `l` move around, `Space` marks files,
and the keys take the marked ones, or the lit one when none is marked:

| Key | Does |
|---|---|
| `⏎` | moves them into the running session's folder for today; without a session it asks where |
| `m` | moves them to a folder you choose |
| `s` | sends them with LocalSend (files, not folders) |
| `y` | copies the files, to paste in a file manager |
| `o` | opens the lit one |
| `x` | takes them off the shelf; the files stay where they are |
| `u` | undoes the last `x` or move |

Or drag a tile into another app, a folder in the file manager or a page that takes uploads: the one
you grab, or all the marked ones when it's one of them. The shelf makes way, and a label with the
file's name or how many there are follows the pointer; its edge lights up over a window that takes
files. The app is offered a copy, and the files stay on the shelf. `Esc`, or letting go where nothing
takes files, brings the shelf back.

A move never replaces a file that's there: yours becomes “name (2)”.

## Tray

Apps that keep running in the background (launchers, chat apps, Steam, Nextcloud, …) don't
crowd the bar: it shows **one icon** (stacked layers) with how many there are, peach when one
wants your attention, and nothing at all when none are running. Click it, or press `mod+t`,
for a popup at the top right listing them with their icons:

- `j k` move, `⏎` (or click) opens the app
- `m` (or `l`, `→`, right-click) shows the app's own menu right there: Show, Settings,
  Quit…, submenus and checkboxes included (`h` / Esc back)
- `x` twice quits it (through its own Quit)
- middle-click does its second action, `q` / Esc closes

The bar is the tray host (StatusNotifierItem / AppIndicator, the kind KDE, GNOME and waybar
use), so apps built with libappindicator, ksni, Electron or Qt all work; very old apps that
only know the X11 "XEmbed" tray don't show. Move or remove the icon with the bar arranger
("Tray") like any other module.

## Updates

A package icon with a number appears on the bar when updates are waiting (nothing when
you're up to date). It turns peach when Arch has posted news since your last upgrade; that's
where Arch says an update needs you to do something by hand, so read it first. Click it, or
press `mod+u`: the **Packages** popup opens on its **Updates** view (`3` or Tab in it):

- the list: **Arch news** first, then **official** packages and **AUR** packages, each with
  old → new version (`j k`, ⏎ opens the news post or the package's page)
- **Update** (`u`) runs `yay -Syu` as a job on the **Activity** view, like an install: you
  answer pacman's "go ahead?" there, the password comes from the admin prompt, and it carries
  on if you close the popup. A notification says when it's done, and when a new kernel means
  you should restart. yay's menus for diffs and for leaving updates out don't appear. `r`
  checks again. While an install is running it asks you to wait: pacman does one thing at a time
- **Never automatic.** The check uses `checkupdates` (pacman-contrib), which works on its own
  copy of the package database, so it can't leave you with a partial upgrade. It runs a
  minute and a half after login, every 3 hours, and right after anything is installed:
  a few seconds of network, nothing in between.

`dusk install` sets up **yay** (from the AUR's prebuilt `yay-bin`) for software that isn't in
the official repos. AUR packages are made by other users, not checked by Arch: look at
what yay shows you before saying yes, and Dusk never installs from the AUR by itself.

## Packages

`mod+i` opens **Packages**: search, install and uninstall, from the official repos and the
AUR, without a terminal. Installs run in the background (`dusk-pkg`): closing the popup, or
an Esc too many, doesn't stop them. Its views: Search, Installed, Updates (above) and
Activity (Tab, or `1` to `4`).

- **Search** as you type: official packages first, then the AUR with what tells you whether
  to trust it: votes, popularity, and **out of date** / **orphan** in peach. `⏎` shows the
  details: size, dependencies, website, and for the AUR the maintainer and the **PKGBUILD**
  (the script that builds it on your computer: read it), then `⏎` again installs.
- **Installed** lists what you installed yourself (not the hundreds of dependencies); `x`
  shows what uninstalling takes along (the dependencies only it needed), `x` again does it.
  What Dusk itself needs (i3, kitty, NetworkManager, …) can't be uninstalled here.
- **Activity** follows the job: the steps (package lists, download with its speed, build,
  install, finish) with a progress bar, and the job's terminal under them, with the file being
  fetched or built pinned at its foot. What's waiting and earlier jobs (`⏎` opens a log) show
  when nothing runs. `x` twice stops a job while it's still downloading or building (nothing
  has changed yet); once pacman is installing it finishes, so nothing is left half-done.
- **The bar** shows the running job ("obs-studio · downloading 42%"), peach when it needs
  you; a notification says when it's done (or why not, with **Show log**).
- **Questions** pacman or yay ask on the way show on the terminal, and **nothing is answered
  for you**. A yes or no gets two buttons: `y`, `n` or `⏎` (the solid one) answer it, and the
  key line says what `⏎` does. Anything else (which provider, a number) gets a field showing
  your answer and what that number picks. `i` types into the terminal at any time, `Esc` stops
  typing, `Ctrl+C` there stops the job. With the popup closed, a notification says it's waiting.
  yay's menus for editing or comparing build scripts, rebuilding from scratch and leaving
  updates out are off.
- **Your password** comes from the admin prompt (pkexec). A rule `dusk install` adds keeps it
  for the job that asked for a few minutes, so an AUR install asks once.
- Installs are `-Syu` with the package: on Arch, installing onto an out-of-date system is
  how things break, so waiting updates come along (the popup says so first).
- Logging out or shutting down ends a running job: the power menu warns first.

## Passwords

Your **Bitwarden** vault, the Dusk way. Bitwarden does the hard parts: the encryption, the
syncing with your phone, and filling in passwords in the browser (its own extension, e.g.
[Bitwarden for Firefox](https://addons.mozilla.org/firefox/addon/bitwarden-password-manager/)).
Dusk adds a quick way in, through [rbw](https://github.com/doy/rbw), a small Bitwarden
client that keeps the unlocked vault in memory:

- **`mod+Shift+p`** or the **Passwords** tile in quick settings opens it. When it's locked,
  the Dusk prompt asks for your master password (and a two-step code if you use one); the
  first time, it asks for your Bitwarden email (and server, if you host your own) and logs in.
- `/` search, `j k` move, **⏎ copies the password**, `u` the username, `t` the two-step code,
  **`a` types username ⇥ password** into the window you came from (`A`: just the password),
  `o` the details (`v` shows the password, `w` opens the website), `r` syncs, `L` locks.
- **Copies are careful:** marked as a password so clipboard history (and other clipboard
  managers) skip them, and cleared from the clipboard after 30 seconds.
- **Locks itself** when the screen locks (and before suspend), and after 15 minutes unused.
- The master password prompt is `dusk-pinentry`, so anything else that asks through pinentry
  (gpg, for example: `pinentry-program /usr/local/bin/dusk-pinentry`) gets the same prompt.

## Admin password prompt

Some apps ask for admin rights through polkit instead of `sudo` (`pkexec`, installers,
GParted, mounting internal disks, …). Without a polkit agent those requests just fail
("no polkit authentication agent", pkexec's error 127). `dusk-auth` is that agent: it starts
with i3 and, when an app asks, shows a popup in the middle of the screen with what's asking,
the command it wants to run, and a password field (⏎ Allow, Esc Cancel). Everything else goes
dark behind it, other popups too (the Updates or Packages popup that asked, say), except the
bar, so it's plain what wants your password. The same goes for the vault's unlock prompt. The keyboard is grabbed while it's
open. polkit checks the password itself; Dusk never stores it. Wrong passwords say so and let
you try again (after 3 in a row, Arch locks the account for 10 minutes).

## File and folder picker

When an app asks for "Choose a folder…", "Open…" or "Save as…" through `zenity` (many Rust
and Tauri apps do when there's no desktop portal, like Craft Anything), Dusk opens its own
picker. Nothing extra to install: the installer puts a small `zenity` command in
`/usr/local/bin` that runs `dusk-pick zenity`. If you ever install the real zenity, it takes
over. Apps with their own picker (Firefox, most GTK and Electron apps) keep theirs.

Places on the left (Home, Desktop, Documents, Downloads, Pictures, Videos, Music, Context,
Computer, then plugged-in drives), the folder you're in on the right, folders first. It opens
where you last chose something.

- `j k` move · `l` open a folder · `h` (or Backspace, right click) up · `g G` top and bottom
- `/` filters as you type; type a path (`~/…` or `/…`) and ⏎ goes there
- Choosing a folder: ⏎ chooses the lit one, `c` (or **This folder**) the one you're in
- Opening several: Space marks, ⏎ opens them all
- Saving: type the name and ⏎. A file that's there already asks once more (red), a folder's
  name goes into it
- `n` new folder · `.` hidden files · `~` home · `f` the next file type (when the app gives
  some) · `1`–`9` a place · Tab between places, files and the name · Esc cancels
- The mouse: click lights, a double click opens or chooses, the wheel scrolls

It also answers zenity's message boxes (`--question`, `--info`, `--warning`, `--error`) in the
Dusk style. Try it: `dusk-pick files --directory` (or `zenity --file-selection`).

## LocalSend (share with phones)

Dusk speaks the [LocalSend](https://localsend.org) protocol itself, so any phone or computer
running the LocalSend app on the same network can swap files with it. No account and no
internet: it all stays on your Wi-Fi, encrypted (HTTPS with a certificate made on first use).

- **Receiving** is off until you turn it on: the **LocalSend** tile in quick settings, Settings →
  Notifications & sharing, or `dusk-send on`. While it's on, other devices see this one by its name
  (your hostname, or the one you set in Settings).
- **Every offer asks first**: a notification says who wants to send what ("Pixel 8 wants to
  send 3 photos · IMG_2041.jpg, … · 12.4 MB") with **Accept** and **Decline** (`mod+g`, then `y` or `n`); no answer in a
  minute declines it. While it arrives the notification shows the progress, and at the end
  **Open** shows the file or its folder. Text messages show in a notification with **Copy**.
- **Sorted into Downloads**: files go to `~/Downloads/Pictures`, `Videos`, `Music`,
  `Documents`, `Archives`, `Apps` (apk, AppImage…) or `Other`, by their type. A name that's
  taken gets " (1)". Change the folder in Settings.
- **Sending**: the › on the LocalSend tile (or `dusk-pick send`) opens a popup with the devices
  nearby. Send **files** (`f`: a small file chooser, `j k` move, `l` open, Space picks, Tab
  done), the text on your **clipboard** (`c`), or **type a message** (`i`, then ⏎ sends it to
  the selected device, Esc stops typing). Pick a device with `j k` / `g G` and ⏎ (or click
  it), or `dusk-send FILE…` from a terminal. The other side accepts, and a
  notification follows the transfer.
- **Favourites**: `s` (or the ☆ on a row) stars a device. Favourites stay at the top and show
  even before they're seen on the network (dimmed, "not seen yet"); kept in
  `~/.config/dusk/localsend-favourites.json`.
- `dusk install` opens port 53317 (TCP and UDP) when ufw or firewalld is installed. Nothing
  listens there while receiving is off.

## Music

**Super+Shift+M** opens Music. [mpv](https://mpv.io) does the playing, so it knows every format
ffmpeg does. Closing the popup doesn't stop it: the bar, the now playing card, the lock screen and
the media keys work it as they do any player. While the player runs, Music is in the list of
background apps (`mod+t`): Enter opens it, `x` twice quits it.

One thing plays at a time: a song or video that starts pauses the one before, in Music, a browser or
any other player. The one before stays paused until you play it again; the
now playing card has a line for it with a play button. Tabs of one browser may play together,
and all of them are paused when Music or another program starts; the play key then brings back the
last one.

- **The player** is at the right: the cover (the one in the file, or `cover.jpg` or `folder.jpg` next to
  it; of a video, a picture from it), the buttons, the volume, and the sound as a wave: click it to go
  there. The wave of a long track takes a few seconds the first time; it's kept in `~/.cache/dusk/waves`.
- **Your folder:** `o` chooses it; songs and videos in it and in the folders inside show under
  **Files**. Of a video, only the sound plays. Enter plays one, and the rest of its folder (or of
  your search) becomes the queue. `h` `l` go up and into folders, `/` searches all of them.
- **Addresses:** `i`, then type or paste (Ctrl+V) a radio stream, a file, or a page such as YouTube.
- **Queue:** `a` adds a song, or a whole folder; `J` `K` move one, `x` takes it out, `u` puts it back.
- **Playing:** Space pauses, `n` `p` next and previous, `,` `.` 5 s back and on (`<` `>` 30 s),
  `-` `+` volume, `[` `]` speed, `z` shuffle, `r` repeats the queue, then the one song. `b` repeats a
  part: press it where the part starts, where it ends, and once more to play on. `S` stops the player.
- **Same loudness:** quiet and loud songs all play equally loud, so the volume bar alone says how loud it is.
- **Schedule:** a sleep timer, a time to start and a time to stop; `h` `l` change the time by 10 minutes
  (the sleep timer by 15), `H` `L` by one, `d` chooses once, every day, Monday to Friday or the weekend. At the end it fades
  out. These are systemd user timers, so they work with the popup closed, while you're logged in. They
  don't wake a sleeping laptop.

It goes on with the queue it had last. `dusk-music start` and `dusk-music stop` do what the schedule does.

## Remote (your other PCs)

**Super+Shift+O** lists your other computers. Enter opens the screen of the lit one in a window of its
own, to use it from here with the mouse and the keyboard.

- **Installing it:** `./bootstrap.sh` asks if you want Remote. Yes also installs Tailscale on this laptop and
  starts its service; then sign in once with `sudo tailscale up`. To change your mind, run
  `./bootstrap.sh --remote yes` or `--remote no`. No takes Remote and its key away and leaves Tailscale.
- **What a PC needs:** [Tailscale](https://tailscale.com), signed in to the same account as this laptop, and
  [TailRemote](https://tailremote.com) running. It then shows up by itself; there is nothing to add or type.
  Phones, and computers that others share with you, aren't listed.
- **Waking one:** a PC that answered once can be woken from here. Enter sends the wake signal for up to 90
  seconds and opens the screen as soon as the PC answers; Esc stops. It works on the PC's own network only,
  and the PC has to allow it: waking by network, in its BIOS and in the settings of its network adapter.
  Many PCs don't wake on battery, or once they're shut down.
- **Details:** `o` shows its screen, whether it's on this network, and whether remote unlock and starting at
  login are on in TailRemote.
- `r` looks again, `1`–`9` opens that one. `dusk-remote list` prints the same in a terminal.

What each PC said last is kept in `~/.local/share/dusk/remote.json`, so it can be woken; one that leaves
your Tailscale is forgotten. The window is Chromium's, Chrome's, Brave's or Edge's; without any of them the
screen opens in your browser. A PC whose TailRemote uses another port than 7443 shows as not answering.
