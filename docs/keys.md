# Keys

[← The Dusk manual](README.md)

## Keys

In every popup, and in Settings and Notes, `?` lists all the keys there are (pressing one of them
does it), and the line at the bottom says what Enter will do. Its keys can be clicked too. While
you write in Notes, `:help` shows the list, because `?` searches backwards there.

The shortcuts below work inside a popup too: Super+O in the launcher closes the launcher and
opens quick settings, and pressing the open popup's own key closes it.

| Key | Action |
|---|---|
| `mod+Enter` | kitty |
| `mod+d` / `mod+space` | app launcher (vim keys: `j k` move, Enter opens, `n` opens on the NVIDIA card, `/` searches, Tab the All / Starred tabs, `s` star, `x` hide) |
| `mod+Shift+n` | quick settings, on the Wi-Fi page |
| `mod+Shift+b` | quick settings, on the Bluetooth page |
| `mod+Shift+a` | audio: a slider for notifications and for each app that's playing, and the output/input picker (`h` / `l` or ←/→ change the volume: the lit row's, or everything's on a device) |
| `mod+c` | clock / calendar / weather panel, top right (see [Popups](popups.md#clock-calendar-and-weather)) |
| `mod+slash` | everything in Dusk: every popup with a letter that opens it, and (`Tab`) every keyboard shortcut (`j k` / `Ctrl+d u` scroll). `/` searches, `q` closes |
| `mod+o` | quick settings panel (right edge) |
| `mod+n` | Notes: show or hide (today's class while a session runs) |
| `R` (in Notes' list) | revise: flashcards from the questions in your notes |
| `mod+Shift+m` | Music: your files, radio and the sound of videos (see [Popups](popups.md#music)) |
| `mod+Shift+o` | Remote: opens your other PCs' screens, and wakes them first, if you chose Remote when installing (see [Popups](popups.md#remote-your-other-pcs)) |
| `mod+Tab` / `Alt+Tab` | window switcher (hold Alt, Tab to move, let go to switch) |
| `mod+Shift+v` | clipboard history |
| `mod+g` | notifications: with none on screen, the history; else the keyboard to the one on screen: Enter presses the lit button, `h l` or `1`–`3` choose, `y` / `n` accept / decline, `j k` the next one, `x` closes it, Esc goes back to your window |
| `mod+t` | apps running in the background (tray): open, their menu, quit |
| `mod+i` | packages: search, install, uninstall (installs keep going in the background) |
| `mod+u` | updates waiting (and the Arch news to read first): the Packages popup's Updates view |
| `mod+Shift+p` | passwords (Bitwarden): search, copy, type them in |
| `mod+m` | system monitor: CPU, memory, graphics, network (`1`–`4` in it) and every app with what it uses of them (`b`: btop; also: click CPU or memory on the bar) |
| `mod+Shift+d` | storage: clean up, what takes the space, the biggest files (also: click the disk on the bar) |
| `mod+grave` | dropdown terminal (press again to hide) |
| `mod+period` | emoji |
| `mod+Shift+Tab` | toggle focus between tiled and floating windows |
| `mod+Escape` / `mod+Shift+e` | power menu: Lock, Suspend, Log out, Restart, Shut down (`h` / `l` or `1`–`5`; log out, restart and shut down ask first, so press twice) |
| `mod+Shift+x` | lock the screen |
| `mod+x` | contexts and sessions (start, end, switch, this week) |
| `mod+Shift+f` | the shelf: files you're carrying somewhere (drop them on the bar to put them there) |
| `mod+Shift+t` | your day: the time in each app, by context (`Tab`: 7 days) |
| `mod+z` | now: timers, reminders and what's running (`i`, then “tea in 5 min”, “call mum 6pm” or “focus 25”) |
| `Print` | screenshot panel: whole screen, drag an area, or the screen in 5 s / 10 s |
| `mod+Shift+s` / `Shift+Print` | screenshot of an area right away (Esc cancels, a click takes that monitor) |
| `Ctrl+Print` | screenshot of the whole screen right away |
| `mod+p` | eyedropper: click a pixel to copy its colour as `#rrggbb` |
| volume / mute / mic / brightness keys | change the level and show it in a small popup at the bottom |
| play / pause, next, previous keys | control what the bar shows: the last player you started or paused (Music, a browser, …) |
| `mod+comma` | Dusk Settings |
| `mod+Ctrl+space` | next keyboard language (Settings › Keyboard & apps) |
| `mod+q` | close window |
| `mod+h/j/k/l` or arrows | focus; add Shift to move |
| `mod+1…0` | workspaces |
| three fingers left / right on the touchpad | the monitor's next / previous workspace; up opens the window switcher (Settings › Mouse & touchpad) |
| `mod+r` | resize mode |

Volume goes up to **200 %**. It stops once at 100 %, plays two low beeps and shows
"Press again for over 100 %". Press again within a few seconds to go louder. Above 100 % the
popup, bar pill and quick settings slider turn peach, because amplifying past 100 % can
distort or strain your speakers. Every step of the volume (and of the brightness) plays a
tone, a little higher the further up you are, and dragging a slider sounds like a ratchet.
It's equally loud whatever the volume (below about 63 % it gets quieter with it: there's nothing
left to turn up). Choose Ratchet, Dial, Watch or Click (a mouse wheel) in Settings → Sound →
Slider tone, use your own short sound file with `click_sound = "~/path/to/click.wav"`, or turn it off with
`volume_sound = false` (Slider sounds). The keys, scrolling
on the bar, quick settings and the audio picker all behave this way.

An app that's playing has its own slider at the top of the audio popup (`mod+Shift+a`): its share
of the main volume, so 100 % is as loud as the main volume and never louder. Light it with `k` and
press `h` / `l`, scroll on it, or drag it. It's remembered for the next time the app plays, and
the app's own volume slider (YouTube's, for example) works within it.

Notifications have their own slider there too, first in the list (also in Settings → Sound, or
`notify_volume`). It's how loud the chime is whatever the main volume: at 60 % it sounds like
60 %, also with the main volume at 200 %. It can't be louder than the main volume, and muted is
silent. You hear it once when you stop moving it. When something's wrong (an error, a low battery,
Bluetooth disconnecting, anything urgent) two falling notes play instead, at the same level.
Timers and reminders ring at the main volume,
but never louder than at 100 %, and a sound an app or a website plays itself follows that app's slider.

Screenshots are saved to `~/Pictures/Screenshots` (your XDG pictures folder), copied to the
clipboard as PNG, and announced with a notification. No extra programs are needed.

The **eyedropper** (`mod+p`, or the last button in the screenshot panel) freezes the screen and
shows a magnifier with the colour under the pointer. Click, Enter or Space copies it as
`#rrggbb` and shows a notification with a swatch; `h j k l` (or arrows) nudge the pointer one
pixel, ten with Shift; Esc, `q` or right click cancels.

Rest the pointer on anything on the bar for half a second (*Settings › Comfort* changes that) and a label says what it is, its key, and
what the wheel and the right button do. The key is the one in your i3 config, so it's right when you've
changed it.

Bar: the logo opens the app launcher and the clock opens the clock panel. Wi-Fi and Bluetooth
open quick settings on their page (Esc closes it; `h` goes back to the rest of the panel), volume and
power open their pickers, and CPU/RAM opens btop (themed in your dusk colours). The coffee cup keeps the
screen awake (green while on). Optional `screenshot` and `eyedropper` modules add buttons for those, and `nakaiy` shows the
Maldivian nakaiy: its name in Dhivehi after a star in a ring that fills over its 13 or 14 days,
yellow in Iruvai and teal in Hulhangu; a click opens its tab in the clock panel. On a full bar only the ring stays. The bell beside the clock opens the notification history; the
number on it is how many came while Do not disturb was on or the screen was locked, until you've
looked. Scroll on volume or brightness to change them, right-click volume to mute, and
scroll on workspaces to switch. The ⏮ ⏯ ⏭ buttons control the song or video beside them, in a browser too.

Plug in a USB stick or SD card and its icon appears on the bar (before the status modules),
with a notification when it's plugged in, mounted and unmounted. Click it to open it in the
file manager, mounting it first if needed; right-click asks, then ejects it so it's safe to unplug.
Mounting and ejecting from the bar use `udisks2` (installed by `dusk install`). The `drives`
module is added on its own; list it in a section to put it somewhere else.

No warning is only a colour: an app in the background that wants you gets a `!`, updates with Arch news
to read first say `news`, and the bell is crossed out while Do not disturb is on.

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
  - The clock shows the bell, the date and the time.
  - CPU, RAM and disk free share one **system pill**, quiet until they're high: orange above
    70 % CPU / 80 % RAM / 90 % disk; near the top a warning sign and a bold figure on red.
- **Colourful** gives every module its own colour: pills with an icon cell tinted in that
  colour, buttons as soft tints of theirs, a launcher icon per colour. Everything lights up
  under the pointer, workspaces and window icons one by one.
