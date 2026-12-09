# dusk

A compact, low-power i3 desktop for Arch Linux, written in Rust. Two colour themes:
**Manhattan** (slate with mint, pink and lavender, the default) and **Catppuccin Mocha**.

**Version 0.43.1** · [github.com/Rifuath/Dusk](https://github.com/Rifuath/Dusk) · MIT

![desktop](docs/desktop.jpg)

| Notes (Super+Y), as a see-through side panel | Contexts and sessions (Super+X) |
|---|---|
| ![notes](docs/notes.jpg) | ![contexts](docs/session.jpg) |

| Launcher | Quick settings |
|---|---|
| ![launcher](docs/launcher.jpg) | ![quick settings](docs/quick.jpg) |

| Dusk Settings | Screenshot tool |
|---|---|
| ![settings](docs/settings.jpg) | ![screenshot tool](docs/screenshot.jpg) |

| Lock screen |
|---|
| ![lock](docs/lock.jpg) |

Everything is native Rust on X11: no JavaScript, no Electron, no GTK/Qt. Regular GTK and Qt
apps (Thunar, Firefox dialogs…) are themed to match: dark, in your dusk colours and accent.

| Binary | What it is |
|---|---|
| `dusk` | **Dusk Settings** window (run `dusk` or press `mod+comma`), plus the command-line installer |
| `dusk-bar` | Top bar: logo, launcher icons, keep-awake button, media controls, workspaces, CPU/RAM/disk, USB drives, **updates** (how many, and Arch news), **tray** (one icon for the apps running in the background; `mod+t` lists them with their menus), volume, brightness, battery, Bluetooth, Wi-Fi, clock, power. Two styles: **calm** (one icon colour, a status pill) or **colourful** (two-tone pills) |
| `dusk-pick` | Popups: **quick settings** (toggles, sliders, now playing — vim keys), **app launcher** (real app icons, vim keys with `/` to search, run on the NVIDIA card, calculator and unit conversion), **window switcher**, **clipboard history**, **notification history**, **dropdown terminal**, **emoji**, **clock** (big clock, calendar, weather), Wi-Fi, Bluetooth, audio, power, **screenshot** (screen, area, 5 s / 10 s delay), **eyedropper** (click any pixel, its hex code is copied), **keyboard shortcuts** (`mod+slash`), **LocalSend** send popup, **tray** apps, **passwords** (Bitwarden), **updates**, **packages** (search, install, uninstall), **fans & power** (MSI), **storage** (clean up, what takes the space, big files), **system monitor** (CPU, memory, GPU, network graphs and the apps using them), **contexts** (sessions for classes and work: new downloads and screenshots moved into the day's folder, a PDF at the end) |
| `dusk-notes` | **Notes**: Markdown with vim keys, kept with your class days; #tags, pictures, and what's coming up (dates from any note); Claude reads a class's files and writes a summary, key points, revision questions and the dates it found |
| `dusk-notify` | Notifications (app icons, pictures, action buttons, hover-to-pause, a history of everything it showed) and a **now playing** card with ⏮ ⏯ ⏭ for browsers, Spotify, mpv… |
| `dusk-osd` | Volume / brightness popup while you press the media keys: icon, bar, percent; also fades the screen before it locks |
| `dusk-clip` | Remembers what you copy (text and images) for the clipboard history picker; sleeps until the clipboard changes |
| `dusk-pkg` | Installs and removes packages in the background for the Packages popup, and asks you when pacman or yay have a question |
| `dusk-pinentry` | The master-password prompt for the password vault (and anything else that asks through pinentry) |
| `dusk-auth` | The password prompt when an app needs admin rights (a polkit agent): what's asking, the command, your password |
| `dusk-send` | **LocalSend**: phones and PCs nearby can send you files (you Accept in a notification; they land in Downloads sorted by kind), and you send to them from a popup or Thunar's right-click menu |
| `dusk-wall` | Animated GIF wallpaper (or a static png/jpg), light enough to leave on |
| `dusk-greet` | Login screen for greetd: the lock screen's look on a display of its own (your wallpaper, picture and name, accent password field, Sleep / Restart / Shut Down), or the text console; falls back to the text one if the display can't start |
| `dusk-lock` | Lock screen laid out like a Mac's: your wallpaper, round profile picture and name in the middle, a status line top-right, a password field that shakes when wrong, now playing; checks your password through PAM |

## Install (fresh Arch)

```sh
git clone https://github.com/Rifuath/Dusk.git && cd Dusk
./bootstrap.sh
```

`bootstrap.sh` installs Rust, builds in release mode and runs `dusk install`. That:

1. Detects the machine: VM or not, NVIDIA GPU, battery, Bluetooth, current login manager.
2. Installs packages with `pacman --needed`: i3, kitty, the JetBrainsMono Nerd Font,
   PipeWire, NetworkManager, greetd, and others.
3. Copies the binaries to `/usr/local/bin`.
4. Writes `~/.config/i3/config`, `~/.config/kitty/kitty.conf`, Dusk's zsh setup
   (`~/.config/dusk/zsh/dusk.zsh`), a btop theme, `~/.xinitrc` and `~/.config/dusk/config.toml`.
   Any existing file is backed up as `*.bak-<time>`. `~/.zshrc` is made once and then left to
   you (one line in it loads Dusk's part).
5. Enables NetworkManager, plus Bluetooth, TLP (laptops only) and vboxservice (VirtualBox only).
6. On laptops with NVIDIA (Turing or newer), lets the GPU power off fully when idle (RTD3).
7. Swaps your login manager for `dusk-greet`. It asks before doing this.

Useful flags:

```sh
dusk install --dry-run                    # show what would happen
dusk install --wallpaper ~/Pictures/night.gif
dusk install --mod super                  # default: Alt in a VM, Super otherwise
dusk install --darken 0.4                 # even darker backgrounds
dusk install --no-greeter                 # keep LightDM/SDDM
dusk configs                              # only rewrite the user configs
dusk doctor                               # what's detected / missing
dusk gpu off                              # NVIDIA card off for good (Intel only); `dusk gpu on` undoes it
dusk palette                              # print the colours
```

## Dusk Settings

Run `dusk` with no arguments, or press `mod+comma`. Change things, then press **Apply** (or
Ctrl+S). Your config is saved, the i3 and kitty configs are regenerated, and the running session
reloads in place.

- **Appearance:** theme (Manhattan / Catppuccin Mocha), accent colour, background darkness,
  gaps, borders, and a live preview.
- **Top bar:** the bar as three columns (left, centre, right) and a tray of unused modules:
  drag a module where you want it (or `h` / `l` to move it, Enter to take it off or put it
  back). The clock format is picked from a list that shows each one as it reads now, or
  written by hand under Custom… with the codes explained.
- **Top bar** also has position, height and clock format.
- **Wallpaper:** pick a GIF/PNG/JPG from a grid of thumbnails (or drop one on the window), fill or fit, frame-rate cap, pause
  rules. Videos and huge GIFs get a *Make light GIF* button (ffmpeg) you can pause or cancel.
  **Accent from wallpaper** is a switch next to the picture: it takes the accent from the
  wallpaper (its most common vivid colour, made light enough to read; the dot shows it) and
  keeps following it when you change the wallpaper, so the bar, borders, pickers, GTK apps and
  lock screen re-tint on Apply. Switch it off and your previous accent comes back; picking a
  swatch on the Appearance page turns it off too.
- **Lock screen:** dusk-lock or plain i3lock (no ring), idle timeout, wallpaper, now-playing
  card, preview button.
- **Night & power:** night light schedule and warmth, battery warnings, automatic power saver,
  dimming before the lock, clipboard history on/off.
- **Keyboard & apps:** modifier key, terminal, and a shortcut cheat sheet.
- **Mouse & touchpad:** tap to click (one finger = left click, two = right, three = middle;
  or swap two and three), disable while typing, natural scrolling and pointer speed for the
  touchpad and for mice. Applied with `xinput` at login and on Apply (`dusk input` does it by hand).
- **Fonts:** font and size; add fonts by dropping files or archives on the window (or typing a
  path); a list of the fonts you added, each with *Delete*.
- **Panels & alerts:** weather city and units, notifications on/off (with a test button), how
  long they stay, Do-Not-Disturb, notification history on/off, the volume/brightness popup
  on/off.
- **Apps & icons:** GTK apps (Thunar, file pickers…) follow your dusk theme and accent through
  a generated layer in `~/.config/gtk-3.0/gtk.css` and `gtk-4.0/gtk.css` (your own rules there
  are kept); your installed icon themes as cards with sample icons; click one to use it.
  "Get more" downloads Papirus, Tela (incl. pink), Colloid, Qogir, Fluent, WhiteSur, Kora,
  Luv and Bibata cursors into `~/.local/share/icons`, with no password needed. Downloads can be
  paused or cancelled (nothing half-installed is left), and themes you installed can be
  deleted from their card (×) or with *Remove*. They apply live to running GTK apps through
  xsettingsd.
- **System:** what was detected, plus buttons for *Install / repair*, *Update login screen* and
  *Update binaries*. You type your password once, and the output streams into the window.

Everything works from the keyboard too:

| Key | Does |
|---|---|
| `j` / `k` (or arrows) | move between settings; `Ctrl+d` / `Ctrl+u` five at a time, `g` / `G` first and last |
| `h` / `l` (or arrows) | change the focused setting: off/on, less/more, previous/next option |
| `Enter` / `Space` | toggle, press, or start typing in a text field (`Enter` / `Esc` finishes) |
| `Tab` / `Shift+Tab`, `J` / `K`, `1`–`9`, `0` | change page |
| `/` | search every setting on every page; `↑ ↓` (or `Ctrl+j` / `Ctrl+k`) choose, `Enter` goes there with it focused, `Esc` closes |
| `q` / `Esc` | close (with unsaved changes it asks once; press again to close without applying) |
| `Ctrl+S` | apply |

## Quick settings

`mod+o`, or the sliders button on the bar, opens a panel on the right edge of the screen:

- **Tiles:** Wi-Fi, Bluetooth, Hotspot, Microphone, Do not disturb, Keep awake, Night light,
  Power saver, **LocalSend** (receiving on/off; its › opens the send popup, see
  [LocalSend](#localsend-share-with-phones)), and **NVIDIA card** on laptops that have one. That tile opens a page where you
  turn the card off or on (see [Turning the NVIDIA card off](#turning-the-nvidia-card-off)). The
  first time, it asks for your password once.
- **Sliders:** volume and brightness (brightness only when there's a backlight).
- **Now playing** with ⏮ ⏯ ⏭, when something is playing.
- **Screenshot, Settings, Lock, Power** buttons.

Wi-Fi, Bluetooth and Hotspot have a **details page** inside the panel (the › on the tile):

- **Wi-Fi:** networks to join (asks for the password when needed), and **Share** shows the
  connected network as a QR code that a phone camera can join.
- **Bluetooth:** devices to connect, disconnect or pair (it searches while the page is open).
- **Hotspot:** shares your Wi-Fi connection with other devices. Change its name and password,
  or show a QR code to join. You stay connected to your Wi-Fi: the hotspot runs beside it on
  a second, virtual interface (with `hostapd`, `dnsmasq` and an nftables NAT rule), on the same
  channel as your network. That needs root: the first time, the panel asks for your password,
  passes it to `sudo`, and installs a small helper (`/usr/local/lib/dusk/hotspot`) with a
  sudoers rule for just it, so it never asks again. It needs `hostapd` and `dnsmasq`
  (installed by Dusk; on older installs run `sudo pacman -S hostapd dnsmasq`).

It's driven with vim keys: `h` `j` `k` `l` move (arrows work too), and on a slider `h` / `l`
change it by 5 and `H` / `L` by 1. `Enter` or `Space` toggles or presses, `o` opens a tile's
details page (or the audio picker from the mic and volume), `m` mutes, `g` / `G` jump to the
top / bottom, and `q` or `Esc` closes it. On a details page, `j` / `k` (`Ctrl-d` / `Ctrl-u` for
half a page) move, `Enter` or `l` connects or edits, `h` or `Esc` goes back, `t` switches it on
or off, `s` shows the QR code, `r` scans again, `dd` forgets a network or device, and `y` copies
the password from the QR view. With the mouse you can click tiles, drag or scroll the sliders,
and click a tile's › (or right-click it) for its details page. The bar updates right away when
you switch something.

Older configs don't have the bar button yet: add **Quick settings** in Settings → Top bar.

## Night light and power

- **Night light** makes the screen warmer by changing the screen's colour ramps (no extra
  program runs). Switch it from quick settings, or let it follow a schedule (Settings → Night &
  power: from / until and how warm). Switching it by hand lasts until the schedule flips next.
- **Battery warnings** at 20 %, 10 % and 5 % while unplugged (the last two are urgent).
- **Power saver** turns the compositor off, dims the screen to 40 % and picks the power-saver
  profile (if `power-profiles-daemon` is installed). It switches on by itself below 20 % (you
  choose the level) and off again when you plug in; switch it by hand from quick settings.
- **Dim before locking:** 10 s before the idle lock the screen fades out; touch anything and
  it comes back without locking.

## Launcher extras, clipboard, emoji, windows

- **The launcher uses vim keys.** It opens in **normal** mode:
  - `j` / `k` move, `g` / `G` jump to the first or last app, and `Ctrl+d` / `Ctrl+u` move half a page.
  - Enter (or `l` / `o`) opens the app.
  - `n` opens it **on the NVIDIA card** (through `prime-run`; right-click works too). When the card
    is turned off, the launcher says so instead.
  - `/` starts a new search, and `i` goes back into the current one.
  - `q` or Esc closes it. With a search still active, Esc clears the search instead.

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
  first and last; Enter or Space copies it back. `x`, `dd` or Delete forgets one. `/` searches
  (every word must match; "image" finds pictures); Enter keeps the results, Esc clears. `q` or
  Esc closes. Stored only for you in `~/.cache/dusk/clip`; copies that password managers mark as
  secret are never kept. Turn it off in Settings → Night & power.
- **Notification history** (`mod+n`): every notification, including the ones Do-not-disturb
  kept quiet (marked *missed*), grouped by app with the newest app first, and the highlighted
  one in full on the right. `j k` move, `Ctrl+d` / `Ctrl+u` half a page, `g` / `G` first and
  last. Enter or Space goes to that app's window (or copies the text when it has no window), `y`
  copies. `x`, `dd` or Delete dismisses one, `D` twice clears them all. `/` searches; Enter keeps
  the results, Esc clears. `q` or Esc closes. The last 200 are kept in `~/.cache/dusk/notes`;
  apps can opt out of history by marking a notification transient. Turn it off in Settings →
  Panels & alerts.
- **Dropdown terminal** (`mod+grave`, the key above Tab): your terminal down the left side of
  the screen, full height and a third wide (or the right side, or across the top, and its size:
  Settings → Terminal). Press again to hide it; whatever runs in it keeps running, and it comes
  back on whichever workspace you're on. Works with kitty, alacritty, wezterm, xterm, urxvt
  and st.
- **System monitor** (`mod+m`, or click CPU or memory on the bar): four cards with the last
  minute as a graph: CPU, memory, GPU (the built-in card's busiest engine per app; the NVIDIA
  card only while it's awake, never woken to ask) and network, each with the three apps using
  most of it. `h j k l` move between apps, `x` twice asks one to quit (the desktop's own
  programs can't be ended), `b` or Enter opens btop. It measures only while open.
- **Storage** (`mod+Shift+d`, or click the disk on the bar): three tabs. **Clean** lists what
  can go, each with its size: Rust build folders (test builds; release builds stay), old
  package downloads, AUR build leftovers, thumbnails, old temporary files, crash reports, app
  caches, system logs, unused packages and the Trash. What comes back by itself is ticked;
  one button cleans the ticked ones (it asks first; the password ones share one prompt).
  **Space** walks your home folder like `ncdu`: folders biggest first with a bar for their
  share, `l` in, `h` out. **Big files** lists everything of 50 MB or more. Both delete with
  `x` pressed twice, and `o` shows the item in the file manager; your home folder, `.config`,
  `.local` and your keys can't be deleted from here. Looking takes about a quarter of a
  second.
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

## More than one monitor

Each monitor gets its own bar showing the workspaces that live on it (set
`all_monitors = false` under `[bar]` for the primary one only). The wallpaper and lock screen
already cover every monitor.

## Contexts and sessions

For classes, meetings, anything you come back to every week. **Super+X** (or the context at
the left of the bar) opens the menu.

- **Normal** is no session: your usual folders, nothing moved. The bar says “Normal” (with
  the next class today, peach when it's on now); choosing Normal in the menu ends a session.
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
`w` this week · `1`–`9` · Esc / `q`. While a session runs the menu opens on it: `e` end,
`n` today's notes, `c` ask Claude to sum it up, `o` today's folder, `s` switch. In the forms: `j` `k` move, Enter or `i` to type (`c` clears
first), `h` `l` change a switch or choice, Ctrl+V pastes, Ctrl+S saves.

From a terminal or another key: `dusk-pick ctx --mode start --cmd "College/Mathematics"`,
`dusk-pick ctx --mode end`.

## Notes

**Super+Y** opens Notes. While a session runs, it opens on today's note for that class
(`~/Context/College/Mathematics/09_Dec_2026/Notes.md`). `n` makes another note in that
day's folder (as many as you like). As a side panel, the list goes away once you pick a note. The
list has tabs (`h l`): the **class** (only while a session runs, with just its notes), **All**
(every note in a compact tree of folders, context › session; Enter opens or closes a folder), Tags and Coming up. In
Normal, notes go to `~/Context/Notes`. They're plain Markdown files: they stay with the
class's files, and any editor can open them.

Super+Y again hides it, like the dropdown terminal, and the next press brings it back as you
left it. If the session changed while it was hidden, it goes with it: the new class and
today's note for it, or every note once the session ended. Settings › Panels & alerts › Notes chooses how it shows: a **window** in the middle, or a
**panel down the left or right side** (with its width). **Background opacity** lets what's behind show
through (the text stays solid; it needs the compositor). **Tab** (or Ctrl+B) hides the list for
more room to write, and shows it again. Notes remembers this, and as a side panel it starts with
the list hidden.

- **The list** (left): newest first. `j k` move, `h l` go through the tabs, Enter opens.
  `a` switches between the class and All. `/` searches titles and text. `t` lists the **#tags**, and Enter on one shows
  its notes. Backspace takes the tag away once the search letters are gone (a click on the
  tag does too). `x` deletes the lit note, and so does `:delete` in the editor. Press it
  twice: the note goes to the bin (Trash in the file manager), so you can get it back. `d` shows what's **coming up**: every date written in any note (`2026-12-20`,
  `20 Dec 2026`, `Dec 20, 2026`), soonest first. Enter opens the note at that line.
- **The editor** (right) has vim keys:
  - Moving: `h j k l`, `w b e`, `0 ^ $`, `gg G`, `{ }`, `f t ; ,`, counts, `Ctrl+D/U`.
  - Changing: `i a I A o O`, `x r ~ J`, `d c y` with a motion or `iw aw` (`dd cc yy`),
    `D C Y s S`, `> <`, `p P`, `u` and `Ctrl+R`.
  - Selecting and searching: `v V`, `/ ? n N`.
  - Lists carry on when you press Enter, and Enter on `- [ ] task` ticks it.
  - Markdown is styled as you type: headings, **bold**, *italic*, `code`, links, #tags and
    dates. A picture line (`![name](file.png)`) shows the picture under it.
  - **Ctrl+V** pastes a copied picture into the note (saved next to it), and `:shots` adds
    today's screenshots. `gx` opens the link or file under the cursor.
  - It saves by itself: when you leave insert mode, and after two quiet seconds of typing.
    `:w` and Ctrl+S also save. `Tab` shows the list and goes to it; `Tab` in the list hides it
    again and goes back to writing.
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

## Lock and login screens

- **dusk-lock** is laid out like a Mac's: your wallpaper as it is (only a little darker, or
  blurred: Settings → Lock screen → Blur the wallpaper; or a picture of its own: Lock screen →
  Picture, handy when the desktop has a video or a busy animation), your
  profile picture (Settings → Lock screen → Choose…: cropped to a square, made round, saved as
  `~/.face`, or your initial when there's none) and name in the middle with "Enter Password"
  under it, and a small status line in the top-right corner: keyboard layout, battery, Wi-Fi,
  date and time (12- or 24-hour, like your bar). Start typing and a frosted password field
  with dots and a round → appears; a wrong password shakes it. A **now playing** card near
  the bottom shows the cover, player, song and artist from Spotify, browsers, mpv… Starts on
  idle, before suspend, and with `mod+Shift+x`. `dusk-lock --preview` shows it; any password
  unlocks it but `wrong`.
- **dusk-greet, graphical** (the default; Settings → Lock screen → Login screen): the lock
  screen's look on a small display of its own, started by greetd as the unprivileged `greeter`
  user. It can't read your home, so System → Update login screen (once, it asks for your
  password) makes `/var/lib/dusk/greeter`, a folder of yours it can read; from then on every
  Apply copies your settings (blur included), lock picture and profile picture there, no
  password needed. Type and press Enter; ← → (or the arrows beside the name) picks another
  person when more than one can log in, Tab the session (shown when there's a choice), Esc
  clears the password. Esc on an empty field moves with the keys instead: `j` down to Sleep /
  Restart / Shut Down, `h` `l` along them (or to another person up at the name), Enter to
  press (twice: the first asks), `k` back up, `i` or Esc to type again. The buttons can also
  be clicked, or F11 / F12 pressed twice. It goes away when you log
  in and your session starts its own display. If that display can't start or the screen
  stops, the text login below shows instead (what happened is in
  `/var/cache/dusk-greet/display.log`). `dusk-greet --x --preview` shows it on your desktop.
- **dusk-greet, text** is drawn on the text console in the dusk palette: the date, a block clock, a
  greeting and your name, the password field (and the user field when changing user), and one
  quiet line at the bottom with the session, the keys and the machine's name. It switches the
  console to a sharp Terminus font sized for your screen (about 190 columns on 1080p), so it
  looks like text, not a poster. Tab changes user, ←/→ picks the session, F11/F12 shut down /
  restart (press twice). Boot messages that land on the screen are cleaned up.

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
press `mod+u`:

- the list: **Arch news** first, then **official** packages and **AUR** packages, each with
  old → new version (`j k`, ⏎ opens the news post or the package's page)
- **Update** (`u`) opens a terminal running `yay -Syu`, so you see and answer every question,
  and says when a new kernel means you should restart; `r` checks again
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
an Esc too many, doesn't stop them.

- **Search** as you type: official packages first, then the AUR with what tells you whether
  to trust it: votes, popularity, and **out of date** / **orphan** in peach. `⏎` shows the
  details: size, dependencies, website, and for the AUR the maintainer and the **PKGBUILD**
  (the script that builds it on your computer: read it), then `⏎` again installs.
- **Installed** lists what you installed yourself (not the hundreds of dependencies); `x`
  shows what uninstalling takes along (the dependencies only it needed), `x` again does it.
  What Dusk itself needs (i3, kitty, NetworkManager, …) can't be uninstalled here.
- **Activity** follows the job: the steps (package lists, download with its speed, build,
  install, finish) with a progress bar, what's waiting, and earlier jobs (`⏎` opens a log).
  `x` twice stops a job while it's still downloading or building (nothing has changed yet);
  once pacman is installing it finishes, so nothing is left half-done.
- **The bar** shows the running job ("obs-studio · downloading 42%"), peach when it needs
  you; a notification says when it's done (or why not, with **Show log**).
- **Questions** pacman or yay ask on the way (which provider, import a key, a conflict) come
  up as a Dusk popup wherever you are; nothing is answered for you except the "go ahead?" you
  already said yes to.
- **Your password** comes from the admin prompt (pkexec). A rule `dusk install` adds keeps it
  for the job that asked for a few minutes, so an AUR install asks once.
- Installs are `-Syu` with the package: on Arch, installing onto an out-of-date system is
  how things break, so waiting updates come along (the popup says so first).
- Logging out or shutting down ends a running job: the power menu warns first.

## Fans and power (MSI laptops)

On an MSI laptop quick settings has a **Fans** tile: Enter switches **Eco** mode on and off
(cooler and quieter: no turbo boost), and its › opens **Fans & power**:

- CPU and GPU temperature and fan speed, live
- **Performance:** Eco, Comfort, Sport, Turbo, and **Eco on battery** (switches to Eco when
  the charger comes out, back to your mode when it goes in)
- **Fans:** Auto, Silent, Basic, and **Cooler Boost** (full speed)
- **Battery:** charge to full, or stop at 80 % or 60 % (kinder to a battery that's
  always plugged in)
- The laptop forgets its mode when restarted (it starts on MSI's default): Dusk remembers
  the performance and fan modes you pick and sets them again when you log in

It works through [msi-ec](https://github.com/BeardOverflow/msi-ec). The kernel has a copy,
but newer laptops (and firmware) are only in the AUR's `msi-ec-dkms-git`, which
`dusk install` offers on MSI laptops (or Fans & power → Install it). It's a third-party
driver that talks to the laptop's embedded controller. Changes go through a small root
helper: the first one asks for your password, never again.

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
with i3 and, when an app asks, shows a popup over everything with what's asking, the command it
wants to run, and a password field (⏎ Allow, Esc Cancel). The keyboard is grabbed while it's
open. polkit checks the password itself; Dusk never stores it. Wrong passwords say so and let
you try again (after 3 in a row, Arch locks the account for 10 minutes).

## LocalSend (share with phones)

Dusk speaks the [LocalSend](https://localsend.org) protocol itself, so any phone or computer
running the LocalSend app on the same network can swap files with it. No account and no
internet: it all stays on your Wi-Fi, encrypted (HTTPS with a certificate made on first use).

- **Receiving** is off until you turn it on: the **LocalSend** tile in quick settings, Settings →
  Panels & alerts, or `dusk-send on`. While it's on, other devices see this one by its name
  (your hostname, or the one you set in Settings).
- **Every offer asks first**: a notification says who wants to send what ("Pixel 8 wants to
  send 3 photos · IMG_2041.jpg, … · 12.4 MB") with **Accept** and **Decline**; no answer in a
  minute declines it. While it arrives the notification shows the progress, and at the end
  **Open** shows the file or its folder. Text messages show in a notification with **Copy**.
- **Sorted into Downloads**: files go to `~/Downloads/Pictures`, `Videos`, `Music`,
  `Documents`, `Archives`, `Apps` (apk, AppImage…) or `Other`, by their type. A name that's
  taken gets " (1)". Change the folder in Settings.
- **Sending**: the › on the LocalSend tile (or `dusk-pick send`) opens a popup with the devices
  nearby. Send **files** (`f`: a small file chooser, `j k` move, `l` open, Space picks, Tab
  done), the text on your **clipboard** (`c`), or **type a message** (`i`, then ⏎ sends it to
  the selected device, Esc stops typing). Pick a device with `j k` / `g G` and ⏎ (or click
  it). In Thunar, right-click files → **Send with LocalSend**. The other side accepts, and a
  notification follows the transfer.
- **Favourites**: `s` (or the ☆ on a row) stars a device. Favourites stay at the top and show
  even before they're seen on the network (dimmed, "not seen yet"); kept in
  `~/.config/dusk/localsend-favourites.json`.
- `dusk install` opens port 53317 (TCP and UDP) when ufw or firewalld is installed. Nothing
  listens there while receiving is off.

## Keys

| Key | Action |
|---|---|
| `mod+Enter` | kitty |
| `mod+d` / `mod+space` | app launcher (vim keys: `j k` move, Enter opens, `n` opens on the NVIDIA card, `/` searches) |
| `mod+Shift+n` | quick settings, on the Wi-Fi page |
| `mod+Shift+b` | quick settings, on the Bluetooth page |
| `mod+Shift+a` | audio output/input picker (←/→ changes volume) |
| `mod+c` | clock / calendar / weather panel (click a day to copy its date) |
| `mod+slash` | every keyboard shortcut (`j k` / `Ctrl+d u` scroll, `/` search, `q` close) |
| `mod+o` | quick settings panel (right edge) |
| `mod+y` | Notes: show or hide (today's class while a session runs) |
| `mod+Tab` / `Alt+Tab` | window switcher (hold Alt, Tab to move, let go to switch) |
| `mod+Shift+v` | clipboard history |
| `mod+n` | notification history |
| `mod+t` | apps running in the background (tray): open, their menu, quit |
| `mod+i` | packages: search, install, uninstall (installs keep going in the background) |
| `mod+u` | updates waiting (and the Arch news to read first) |
| `mod+Shift+p` | passwords (Bitwarden): search, copy, type them in |
| `mod+m` | system monitor: CPU, memory, GPU, network and the apps using them (`b` in it: btop; also: click CPU or memory on the bar) |
| `mod+Shift+d` | storage: clean up, what takes the space, the biggest files (also: click the disk on the bar) |
| `mod+grave` | dropdown terminal (press again to hide) |
| `mod+period` | emoji |
| `mod+Shift+Tab` | toggle focus between tiled and floating windows |
| `mod+Escape` / `mod+Shift+e` | power menu: Lock, Suspend, Log out, Restart, Shut down (`h` / `l` or `1`–`5`; log out, restart and shut down ask first, so press twice) |
| `mod+Shift+x` | lock the screen |
| `mod+x` | contexts and sessions (start, end, switch, this week) |
| `Print` | screenshot panel: whole screen, drag an area, or the screen in 5 s / 10 s |
| `mod+Shift+s` / `Shift+Print` | screenshot of an area right away (Esc cancels, a click takes that monitor) |
| `Ctrl+Print` | screenshot of the whole screen right away |
| `mod+p` | eyedropper: click a pixel to copy its colour as `#rrggbb` |
| volume / mute / mic / brightness keys | change the level and show it in a small popup at the bottom |

Volume goes up to **200 %**. It stops once at 100 %, plays two low beeps and shows
"Over 100% · press again". Press again within a few seconds to go louder. Above 100 % the
popup, bar pill and quick settings slider turn peach, because amplifying past 100 % can
distort or strain your speakers. Every step of the volume (and of the brightness) plays a
small gear click at the new level, so you hear how loud it is, and dragging a slider sounds like
a ratchet. Turn it off with `volume_sound = false` (Settings → Panels & alerts → Slider sounds),
or use your own short sound file with `click_sound = "~/path/to/click.wav"`. The keys, scrolling
on the bar, quick settings and the audio picker all behave this way.
| `mod+comma` | Dusk Settings |
| `mod+q` | close window |
| `mod+h/j/k/l` or arrows | focus; add Shift to move |
| `mod+1…0` | workspaces |
| `mod+r` | resize mode |

Screenshots are saved to `~/Pictures/Screenshots` (your XDG pictures folder), copied to the
clipboard as PNG, and announced with a notification. No extra programs are needed.

The **eyedropper** (`mod+p`, or the last button in the screenshot panel) freezes the screen and
shows a magnifier with the colour under the pointer. Click, Enter or Space copies it as
`#rrggbb` and shows a notification with a swatch; `h j k l` (or arrows) nudge the pointer one
pixel, ten with Shift; Esc, `q` or right click cancels.

Bar: the logo opens the app launcher and the clock opens the clock panel. Wi-Fi and Bluetooth
open quick settings on their page (Esc closes it; `h` goes back to the rest of the panel), volume and
power open their pickers, and CPU/RAM opens btop (themed in your dusk colours). The coffee cup keeps the
screen awake (green while on). Optional `screenshot` and `eyedropper` modules add buttons for those. Scroll on volume or brightness to change them, right-click volume to mute, and
scroll on workspaces to switch. The ⏮ ⏯ ⏭ buttons control whatever is playing, in a browser too.

Plug in a USB stick or SD card and its icon appears on the bar (before the status modules),
with a notification when it's plugged in, mounted and unmounted. Click it to open it in the
file manager, mounting it first if needed; right-click asks, then ejects it so it's safe to unplug.
Mounting and ejecting from the bar use `udisks2` (installed by `dusk install`). The `drives`
module is added on its own; list it in a section to put it somewhere else.

The bar has two styles. Switch between them in Settings → Top bar, or with `style` under `[bar]`:

- **Calm** (the default) draws the same modules more quietly:
  - Icons share one colour. Colour only means something: red for low battery, yellow when it's
    getting low, green while charging, grey when muted or disconnected, orange above 100 % volume.
  - Volume, brightness, battery, Bluetooth, Wi-Fi and quick settings fold into one **status
    pill**: Wi-Fi, Bluetooth (while it's on), volume and battery %. Clicking an icon opens its
    page, the battery or the rest of the pill opens quick settings, scrolling changes the
    volume, and right-click mutes. Brightness is in quick settings.
  - The screenshot, eyedropper and settings buttons are plain icons that light up under the
    pointer. Power is the one coloured button.
  - The clock shows the date and the time, with no icon.
  - CPU, RAM and disk free share one **system pill**, quiet until they're high: orange above
    70 % CPU / 80 % RAM / 90 % disk, red near the top.
- **Colourful** gives every module its own colour: pills with an icon cell tinted in that
  colour, buttons as soft tints of theirs, a launcher icon per colour. Everything lights up
  under the pointer, workspaces and window icons one by one.

## Config

Everything in Dusk Settings is stored in `~/.config/dusk/config.toml`. Every key is optional.
You can edit it by hand too:

```toml
theme = "manhattan"  # or "mocha"
darken = 0.0
accent = "pink"            # a colour name, or "#rrggbb"
accent_from_wallpaper = false
font = "JetBrainsMono Nerd Font 9"
terminal = "kitty"

[i3]
modkey = "auto"      # auto | super | alt
gaps = 6
border = 2
compositor = true    # picom for vsync, xrender backend, no shadows/blur
rounded = false      # round tiled windows' corners (a lone window stays square; uses glx)
radius = 8

[panels]
weather_location = ""   # "" = from your IP
units = "c"
notifications = true
notify_timeout = 6
media_card = true
osd = true              # volume / brightness popup
volume_sound = true     # a click for each volume / brightness step
click_sound = ""        # your own click (wav, ogg, flac); empty = the built-in gear click
clipboard = true        # clipboard history (dusk-clip)
notify_history = true   # notification history (mod+n)

[gtk]
icon_theme = "Papirus-Dark"
cursor_theme = "Bibata-Modern-Classic"
gtk_theme = "Adwaita-dark"

[lock]
style = "dusk"       # dusk | i3lock
idle_minutes = 10
show_wallpaper = true
show_media = true     # now playing card on the lock screen

[night]
schedule = false     # night light by itself between from and until
from = "20:00"
to = "07:00"
temperature = 4000   # kelvin; lower is warmer

[power]
battery_alerts = true
saver_auto = true    # power saver by itself below saver_at % on battery
saver_at = 20
dim_before_lock = true

[touchpad]
tap_to_click = true
tap_buttons = "lrm"         # 2-finger tap = right, 3 = middle ("lmr" swaps them)
disable_while_typing = true
natural_scroll = false
speed = 0.0                 # -1.0 … 1.0

[mouse]
natural_scroll = false
speed = 0.0

[bar]
height = 22
position = "top"
all_monitors = true  # a bar on every monitor
left = ["logo", "context", "caffeine", "media"]   # "launchers" for app buttons
center = ["workspaces", "mode", "cpu", "mem", "disk"]
right = ["theme", "volume", "brightness", "battery", "bluetooth", "wifi", "clock", "quick", "power"]
launchers = [["\U000F018D", "kitty"], ["\U000F0239", "firefox"], ["\U000F024B", "thunar"]]   # [glyph, command]

[wallpaper]
path = "~/Pictures/night.gif"
max_fps = 15
pause_on_battery = true
pause_when_covered = true
```

After a hand edit, run `dusk configs` and then press `mod+Shift+r`.

## Why it's low power

- **No GPU rendering.** The bar and pickers draw with cairo on the CPU, and only when a value
  changes. picom runs only for vsync (no tearing) in its cheapest mode: CPU backend,
  damage-only repaints, no shadows/fading/blur, and fullscreen apps bypass it. Turn it off in
  Settings → Appearance for zero compositor cost. Rounded window corners (off by default)
  switch picom to its GPU backend, the only one that draws the border round the corner.
- **Wallpapers are decoded once, one frame at a time.** Only the frames that fit `max_fps` and
  `budget_mb` are kept, pre-scaled to the screen. Videos and huge GIFs can be turned into a
  light GIF in Settings → Wallpaper (“Make light GIF”, needs ffmpeg).
- **Panels only tick while open.** The clock panel updates every second, but only while it's
  on screen. Media and notifications are event-driven: playerctl and D-Bus push changes. Weather is fetched from wttr.in when you open
  the clock panel, cached for 30 minutes.
- **No busy loops.** The clock wakes once a minute. Workspaces come from i3 events and
  volume from PipeWire events. CPU/RAM are read every 5 s, Wi-Fi/battery every 20 s.
  When idle, `dusk-bar` uses about 15 MB of RAM and about 65 ms of CPU a minute (0.1 %),
  starting no programs: Wi-Fi, wired and Bluetooth come from NetworkManager and BlueZ over
  D-Bus (a check costs ~3 ms, where `nmcli` and `bluetoothctl` cost ~110 ms). Updates: a
  5 s look at pacman's database (2.7 µs) clears the count as soon as an update is done; the
  network check (~1 s of CPU) runs every 3 h and once pacman has been quiet for 2 min.
- **No idle threads waking.** Dusk opens its D-Bus sockets itself: when zbus does it, a
  thread from its pool stays behind waking twice a second (bar, notifications, password
  agent).
- **Pickers are short-lived processes.** They exit when you close them, so they cost nothing.
  The clipboard recorder sleeps until X reports a new copy, and night light / battery checks ride
  on the bar's once-a-minute wake-up.
  The volume/brightness popup is the same: it only exists for 1.5 s after a key press.
- **The GIF wallpaper does all its work up front.** Every frame is scaled once at start-up and
  stored on the X server, so showing a frame is just a background swap. Frames are merged to
  stay under `max_fps`, which keeps the animation's speed. The animation stops completely
  (zero wake-ups) while any window covers the workspace, while on battery, or while the
  screen is blanked.
- **kitty:** no cursor blinking, synced to vblank.
- **The shell** (zsh, Settings → Terminal) has no framework and no clock: the prompt runs one
  `git status` per command, only inside a repository, and nothing between prompts. It starts
  in about 50 ms.
- **The lock screen draws only when something changes**, and its clock wakes once a minute.
  Now playing comes from one `playerctl --follow` process (no polling) that stops on unlock.
- **The login screen's display is its own**, started only while it's showing and gone once you
  log in (Settings → Lock screen → Login screen → Text starts none at all).
- **Laptops:** TLP, plus NVIDIA RTD3 so the dGPU is fully off unless you `prime-run` something.

### Turning the NVIDIA card off

The Intel GPU always drives the screen. While the NVIDIA card is on, apps use it only when you
`prime-run` them, and it sleeps when idle. To switch it off completely, so nothing can wake it,
use the **NVIDIA card** tile in quick settings, run `dusk gpu off`, or use **Turn off** under
Settings → System. All three use one small root helper (`/usr/local/lib/dusk/gpu`) with a
sudoers rule for just that helper, so you type your password only the first time.
`dusk gpu on` (or **Turn on**) brings it back, and `dusk gpu` shows its state.

- **Off** blocks the driver, removes the card from the PCI bus at every boot (a udev rule in
  `/etc/udev/rules.d/00-dusk-nvidia-off.rules`) and lets its PCIe slot power down. Your
  session's X server holds the driver, so the card turns off when you **log out**. A small
  root job (`dusk-gpu-off`) waits for that. It stays off across reboots.
- **On** removes the rule and brings the card back immediately. **Log out and back in** so
  `prime-run` can use it.
- Both rebuild the boot image (`mkinitcpio -P`), because it carries the driver settings.
- It refuses to turn the card off if it's the only GPU, as on desktops.

## In a VirtualBox VM

- The setup detects VirtualBox and adds guest utils plus `VBoxClient-all` (clipboard, auto-resize).
- `mod` defaults to Alt because Windows grabs the Super key.
- kitty needs OpenGL. Without 3D acceleration it uses Mesa's software renderer, which works
  but costs some CPU. Use `--terminal xterm` if you'd rather avoid that.

## Layout

```
crates/core    theme (Mocha + darken), config, i3 IPC, X11/cairo/pango helpers, sysfs readers
crates/bar     dusk-bar
crates/pick    dusk-pick (list UI + sources + calendar + screenshot tool)
crates/wall    dusk-wall
crates/greet   dusk-greet (greetd IPC, the graphical screen through crates/lock's face, console UI)
crates/notify  dusk-notify (D-Bus notification server, popups, now-playing card)
crates/lock    dusk-lock (X11 lock screen + small PAM binding); its look (face.rs) is shared with dusk-greet
crates/osd     dusk-osd (volume / brightness popup, dim before lock)
crates/clip    dusk-clip (clipboard history recorder)
crates/notes   dusk-notes (vim editor, Markdown styling, Claude through the claude CLI)
crates/setup   dusk (Settings GUI + installer)
templates/     i3, kitty, zsh, picom, btop, xinitrc, greetd — rendered with your settings
```

To build: `cargo build --release`. Needs `cairo`, `pango` and `pam` (plus `pkgconf`).
No clang/bindgen is needed: the PAM binding is hand-written in `crates/lock/src/pam.rs`.

## Changelog

| Version | What changed |
|---|---|
| 0.43.1 | Notes: a left side panel; Tab shows or hides the list; the list goes once you pick a note in a side panel; more than one note a class day (n); a compact folder tree |
| 0.43.0 | Notes: a tab for the running class and an All tab with folders (context › session) you open and close; new notes follow the session; Ctrl+B back puts you in the list |
| 0.42.0 | Notes: Super+Y shows and hides it, as a window or a see-through panel on the right; follows the session; h l tabs, Ctrl+B hides the list; Claude's progress in the session menu; no notifications over the lock screen; clearer Restart/Shut Down confirm |
| 0.41.0 | Sessions: schedules are picked, not typed (days as buttons, times with h l or typed like 930, more than one time a week); Notes: delete a note to the bin (x twice), Backspace clears the tag filter |
| 0.40.1 | Notes: Claude in Settings (turn it off, install Claude Code and sign in, choose the model); see what Claude is doing while it works (each file it reads, the links it opens, the time so far) |
| 0.40.0 | Notes (mod+y): Markdown with vim keys, kept with each class day; #tags, pictures (paste with Ctrl+V), what's coming up from any note; Claude sums up a class from its files (summary, key points, dates, revision questions), writes course overviews and answers questions |
| 0.39.2 | Sessions: new files saved to your home, Desktop, Documents, Videos or Music move into the day too; files already there at the start stay, even when edited; ~/Dev and ~/Context are never touched |
| 0.39.1 | Sessions: workspaces stay as they are; pictures saved into ~/Pictures move too (only files made during the session); files go straight into the day's folder; day folders named 09_Dec_2026 |
| 0.39.0 | Contexts and sessions (mod+x, the bar's left side): Normal or the running session in the bar; new downloads and screenshots sorted into the session's day folder (Images, Documents…), a PDF of the screenshots at the end, schedule reminders, this week |
| 0.38.0 | Login screen follows your settings on every Apply (blur, lock picture, profile picture) once Update login screen has run; clearer power buttons; vim keys there (Esc, h j k l, Enter twice, i to type). The picture chooser is a grid of thumbnails |
| 0.37.1 | Login screen fixes: its display now starts (it falls back to text no more) and shows your wallpaper. A picture just for the lock and login screens (Settings → Lock screen → Picture), for when the desktop has a video or animation |
| 0.37.0 | Graphical login screen: the lock screen's look (your wallpaper, picture and name, the accent password field, Sleep / Restart / Shut Down) on its own small display, with the text login as a fallback; Settings → Lock screen → Login screen (Graphical / Text, preview); Update login screen copies your wallpaper and picture |
| 0.36.3 | Headphones stay switched: the sound no longer bounces back to the speaker when earbuds connect during a call (it follows only toward headphones and moves again when Meet puts it back); picking an output in the audio menu moves everything there; the earbuds' battery shows on the bar only at 15 % or below |
| 0.36.2 | Lock screen: a wrong password shows in a small tag under the field (with the number of tries) instead of filling the field |
| 0.36.1 | Bluetooth headphones: the sound switches to them when they connect even if the system doesn't make them the default; a notification on connect and disconnect (with the battery), and the bar updates at once |
| 0.36.0 | Bluetooth battery (earbuds, headphones, mice): next to the Bluetooth icon on the bar (red at 15 % or below), in quick settings and the device list; a notification at 15 % and 5 % |
| 0.35.1 | Lock screen easier to read on a blurred wallpaper: darker veil, the password field always shown (bigger, accent while typing, red when wrong), a darker and wider music card, shadows under the text |
| 0.35.0 | Lock screen laid out like a Mac's: your wallpaper (sharp, or blurred in Settings), picture and name in the middle, a status line top-right (keyboard layout, battery, Wi-Fi, date and time) in the bar's font and icons, an accent password field that shakes on a wrong password. Audio follows the default output: connect headphones mid-call and every stream moves to them, even ones an app pinned to the speaker |
| 0.34.0 | System monitor (`mod+m`, or click CPU or memory on the bar): CPU, memory, GPU and network as graphs of the last minute, each with the three apps using most of it; `x` twice asks an app to quit, `b` opens btop |
| 0.33.1 | The colourful bar style is now the calm bar with colour: the same status and system pills, plain buttons and clock, each icon in its own colour (Wi-Fi peach, Bluetooth green, volume sky, CPU pink…) |
| 0.33.0 | Storage (`mod+Shift+d`, or click the disk on the bar): **Clean** (Rust build folders, old package downloads, AUR leftovers, thumbnails, temp files, crash reports, app caches, logs, unused packages, Trash; sizes shown, one password for all), **Space** (folder sizes, biggest first, like ncdu), **Big files** (50 MB and up); delete with `x` twice, settings and keys protected |
| 0.32.3 | The bar shows the charger going in or out at once (it was up to 20 s), with a “Charging” notification on plug-in; brightness on the bar updates instantly; a charge limit (“Not charging”) still shows as plugged in |
| 0.32.2 | Power: the bar uses about 76 % less CPU (Wi-Fi and Bluetooth over D-Bus instead of starting `nmcli` / `bluetoothctl` every 20 s), and the bar, notifications and password agent no longer wake twice a second for nothing; the updates check runs once after a series of installs instead of after each |
| 0.32.1 | Fix: the updates count on the bar clears a few seconds after an update finishes (it was up to two minutes), however you update |
| 0.32.0 | Settings → Terminal: kitty background opacity; zsh with Dusk's prompt (folder and git as plain coloured text, no filled blocks, no clock; two lines or one), fzf (Ctrl+R, Ctrl+T, Alt+C, Ctrl+Shift+F scrollback), suggestions, colours while typing, vim keys, live preview, install missing packages from the page. Dropdown terminal down the left side, full height, a third wide (or right / top, sized). Louder slider click at low volume |
| 0.31.3 | Fix: closing the last window on a workspace with `mod+q` moves the keyboard away first, so an app that hides to the tray (e.g. a download manager) no longer reacts to keys afterwards (a lone Alt opened its menu) |
| 0.31.2 | Fixes: closing a window with `mod+q` (Alt as the modifier) no longer makes the app open its menu bar; when a workspace is left empty the keyboard goes to the desktop instead of a hidden app; the slider click is audible below 55 % volume; the shortcuts list names the newer popups |
| 0.31.1 | Slider sounds: a small gear click for each step of the volume and the brightness (keys and sliders; dragging sounds like a ratchet), built in; use your own with `click_sound` (Settings → Panels & alerts) |
| 0.31.0 | **Packages** (`mod+i`): search the official repos and the AUR, install (AUR: read the PKGBUILD first) and uninstall; jobs run in the background with progress on the bar and in the popup, questions from pacman or yay pop up, one password per job. Fixes: the tray and USB drive icons show on the bar again; password and question prompts get the keyboard even over another popup; tray apps without a name get their real one |
| 0.30.2 | Updates popup: the Update button can be reached with the keyboard (`j` past the last update, `G` or `Tab`, then Enter) |
| 0.30.1 | Fans & power: the performance and fan modes you pick come back after a restart (the laptop forgets them); "MSI default (not set)" shows when no mode is set |
| 0.30.0 | **Updates**: a bar icon when updates are waiting (peach when there is Arch news to read first); `mod+u` lists official and AUR updates and the news, and Update runs `yay -Syu` in a terminal; never automatic. **yay** set up by `dusk install`. **Fans & power** for MSI laptops (msi-ec from the AUR): Eco / Comfort / Sport / Turbo, fan modes, Cooler Boost, live temperatures, battery charge limit, Eco on battery |
| 0.29.0 | **Passwords**: your Bitwarden vault through rbw, from `mod+Shift+p` or quick settings: search, copy the password, username or two-step code (marked secret, cleared after 30 s, kept out of clipboard history), type them into any window, details; unlocks with a Dusk prompt (dusk-pinentry) and locks with the screen. Browsers autofill with the Bitwarden extension |
| 0.28.0 | **Tray**: apps running in the background (StatusNotifierItem / AppIndicator) show as one icon on the bar with how many; click it or press `mod+t` for a popup listing them: open one, go through its own menu, or quit it (`x` twice) |
| 0.27.0 | **Admin password prompt** (dusk-auth): a polkit agent, so pkexec, installers and other apps that ask for admin rights get a Dusk popup showing the app, the command and a password field, instead of failing with "no polkit authentication agent" |
| 0.26.1 | LocalSend: sending to phones works (newer LocalSend apps want the sender's certificate); send popup gets favourites (starred devices stay on top, even before they're seen), typing a message, and more vim keys |
| 0.26.0 | **LocalSend** (dusk-send): phones and PCs nearby can send you files, each offer asks first in a notification (Accept / Decline), files land in Downloads sorted into Pictures, Videos, Music, Documents, Archives, Apps, Other; send from a popup (file chooser or clipboard text), the quick settings tile or Thunar's right-click menu; on/off in quick settings and Settings |
| 0.25.4 | Lock screen: more room between the profile picture and name and the password field |
| 0.25.3 | Lock screen: the clock, profile picture, name and password field sit together as one centred group |
| 0.25.2 | Lock screen redesigned: centred big clock in your 12/24-hour format, large round profile picture, password pill with a ⏎ button, now-playing card at the bottom. Login screen: smaller console font (about 190 columns on 1080p, set by the greeter itself), centred layout like the lock screen |
| 0.25.1 | Redesigned screenshot popup (labelled tiles); new login screen layout that fills the console, with a Terminus console font sized for the screen |
| 0.25.0 | Eject asks first; clock format from a list (or custom, explained); choose a round profile picture; drag-and-drop bar modules; the lock screen shows ~/.face again |
| 0.24.0 | Rounded corners for tiled windows (Settings → Appearance), with the outline drawn round them; a lone window stays square |
| 0.23.1 | Quick settings corners all match (and the focus ring follows them); calmer date popup; redesigned notifications and now-playing card |
| 0.23.0 | USB drives on the bar (open, eject, notifications when plugged in / mounted / unmounted); calm bar shows CPU, RAM and disk as one system pill; colourful bar redone with tinted cells, soft buttons and hover highlights |
| 0.22.3 | Media buttons on the bar and in the now-playing card, notification actions and the close strip light up under the pointer; the close strip is quiet until hovered |
| 0.22.2 | Bar (calm): keep awake on is an accent cup on a soft tile instead of green; launcher icons are muted and light up one by one under the pointer, like the buttons beside them |
| 0.22.1 | Settings: pages no longer run under the Apply bar; tall pages scroll (wheel, or `j` / `k` follows the focus) with a thin scrollbar |
| 0.22.0 | New power menu: your name, uptime and battery on top, five big tiles (Lock, Suspend, Log out, Restart, Shut down) with `1`–`5` shortcuts, and a clearer "Restart?" confirm on the tile itself |
| 0.21.0 | Calm bar style (the new default): one icon colour with colour only for state, a status pill for Wi-Fi / Bluetooth / volume / battery, plain utility icons with a hover highlight, date + time clock, CPU / RAM / disk only when busy; the old look is `style = "colourful"` |
| 0.20.2 | Esc closes the Wi-Fi or Bluetooth page opened from the bar (`h` still goes back to quick settings) |
| 0.20.1 | The bar's Wi-Fi and Bluetooth icons (and `mod+Shift+n` / `mod+Shift+b`) open quick settings on its Wi-Fi or Bluetooth page instead of the old popup |
| 0.20.0 | The launcher has vim keys (`/` searches, `j k` move) and a new look without the search icon: two-line rows, highlighted matches and a NORMAL / SEARCH mode line; `n`, Ctrl+Enter or right-click opens an app on the NVIDIA card |
| 0.19.0 | Turn the NVIDIA card of a hybrid laptop off for good (Intel only) or back on: an NVIDIA card tile in quick settings, `dusk gpu on\|off`, and Settings → System; off finishes when you log out, and the password is asked only once |
| 0.18.0 | Volume goes up to 200 %: it stops once at 100 % with a warning (press again to go louder), and shows the boost in peach; every volume change plays a short beep at the new level (`panels.volume_sound`) |
| 0.17.2 | Hotspot works while you stay on Wi-Fi and shares that connection: it now runs with hostapd (Intel cards refused it through NetworkManager); the one-time password installs a small root helper; turning Wi-Fi off stops the hotspot |
| 0.17.1 | Hotspot asks for your sudo password only once (it then installs a sudoers rule for just that command), and says when too many wrong tries have locked sudo; the number pad types digits in password and text fields; quick settings shows the keys for the focused tile along the bottom |
| 0.17.0 | Quick settings details pages for Wi-Fi, Bluetooth and the new Hotspot tile: join networks, share the connected Wi-Fi as a QR code, pair devices, and a portable hotspot that shares your Wi-Fi (editable name and password, QR code to join); all with vim keys; Screenshot moves to the bottom row |
| 0.16.2 | See-through bar: a Background opacity slider on the Bar page lets the wallpaper show through (needs the compositor; the bar goes solid while it is off); Dusk Settings opens only one window, and opening it again focuses the open one |
| 0.16.1 | Dusk Settings opens faster and never freezes: slow work (hardware check, fonts, wallpaper preview, picture scan) runs on a background queue with loading spinners; wallpaper thumbnails are cached; the GPU is found without waking it; sidebar, row text and footer no longer get cut off or overlap |
| 0.16.0 | Mouse & touchpad page in Dusk Settings (tap to click with 1/2/3 fingers = left/right/middle, disable while typing, natural scrolling, pointer speed); quick settings button moved to the right of the bar |
| 0.15.0 | Notification history picker (mod+n), dropdown terminal (mod+grave), accent colour from the wallpaper (switch on the Wallpaper page) |
| 0.14.0 | Dusk Settings: vim keys (j k move, h l change, Tab pages), / search over every setting, q / Esc close, new tiled look |
| 0.13.0 | New clipboard history picker (cards, thumbnails, full preview, vim keys, `/` search, `x` / `dd` to forget) |
| 0.12.0 | New emoji picker (grid, category tabs, vim keys, `/` search); shortcuts popup scrolls with vim keys and searches with `/` |
| 0.11.0 | Keyboard shortcuts popup (mod+slash, read from the running i3 config); Dusk Settings shows in the window switcher |
| 0.10.1 | Quick settings panel opens on the right edge |
| 0.10.0 | Eyedropper (mod+p), real screenshot icon, new fast window switcher (icon strip, bar hidden) |
| 0.9.0 | Night light, battery warnings, power saver, dim before lock, launcher calculator, clipboard history, emoji picker, window switcher, a bar per monitor |
| 0.8.0 | Quick settings panel on the left edge (tiles, sliders, now playing, vim keys) |
| 0.7.0 | Volume / brightness popup (dusk-osd); btop instead of htop, in the dusk colours |
| 0.6.0 | Frosted lock screen with now playing; login screen restyled to match |
| 0.5.0 | Screenshot tool (screen, area, delays; saved, copied, announced) |
| 0.4.2 | Launcher-style app picker with real icons and rounded corners |
| 0.4.1 | Animated wallpaper shows under picom |
| 0.4.0 | Pause/cancel downloads and conversions, delete icon themes and fonts, Fonts page |
| 0.3.0 | GTK apps follow the dusk theme colours |
| 0.2.1 | Rounded popups, picom on with vsync |
| 0.2.0 | Dark GTK/Qt apps, app icons, light wallpapers (video → GIF), square app windows |

## License

MIT
