# Settings and quick settings

[← The Dusk manual](README.md)

## Dusk Settings

Run `dusk` with no arguments, or press `mod+comma`. Change things, then press **Apply** (or
Ctrl+S). Your config is saved, the i3 and kitty configs are regenerated, and the running session
reloads in place.

- **Appearance:** theme (Manhattan / Catppuccin Mocha), accent colour, background darkness,
  gaps, borders, the compositor, rounded corners, **Dim windows you're not in** (0–40 %,
  15 % to start: the window you're typing in stands out; the bar, popups, notifications and
  fullscreen video never dim; needs the compositor), and a live preview.
- **Top bar:** the bar as three columns (left, centre, right) and a tray of unused modules:
  drag a module where you want it (or `h` / `l` to move it, Enter to take it off or put it
  back). The clock format is picked from a list that shows each one as it reads now, or
  written by hand under Custom… with the codes explained.
- **Top bar** also has position, height, clock format, the logo (Arch, Linux or a moon) and
  **Bar on every monitor** (off: only the main one), and how often CPU/memory and
  Wi-Fi/battery/Bluetooth refresh (longer uses less power).
- **Wallpaper:** pick a GIF/PNG/JPG from a grid of thumbnails (or drop one on the window), fill or fit, frame-rate cap, memory for
  animation (more keeps big GIFs smooth), pause rules. Videos and huge GIFs get a *Make light GIF* button (ffmpeg) you can pause or cancel.
  **Accent from wallpaper** is a switch next to the picture: it takes the accent from the
  wallpaper (its most common vivid colour, made light enough to read; the dot shows it) and
  keeps following it when you change the wallpaper, so the bar, borders, pickers, GTK apps and
  lock screen re-tint on Apply. Switch it off and your previous accent comes back; picking a
  swatch on the Appearance page turns it off too. **Lock screen picture** gives the lock and
  login screens a picture of their own, set as soon as you choose it; *Use desktop's* makes
  them follow the desktop again.
- **Lock screen:** dusk-lock or plain i3lock (no ring), idle timeout, wallpaper, now-playing
  card, preview button.
- **Night & power:** night light schedule and warmth, battery warnings, automatic power saver,
  **Eco on battery** (MSI laptops with msi-ec), dimming before the lock, clipboard history on/off.
- **Keyboard & apps:** modifier key, terminal, **keyboard languages**, and a shortcut cheat
  sheet. Add a language by typing its name or code (Arabic, Dhivehi, `de`…) and clicking it;
  **Make first** picks the one used at login (English by default), **Remove** takes one away.
  With more than one, the bar shows the one in use (`EN`, `DV`, `AR`…): click it, or press
  `mod+Ctrl+Space`, for the next; a toast at the bottom middle says which one you're on. The lock screen always takes your password in the first one
  (and gives yours back after). From a terminal: `dusk kb` (the one in use), `dusk kb next`,
  `dusk kb set ara`, `dusk kb list` (every layout).
- **Mouse & touchpad:** tap to click (one finger = left click, two = right, three = middle;
  or swap two and three), right-click by pressing the pad down in its bottom right corner or
  with two fingers (three = middle), disable while typing, scroll speed for two fingers (30 to
  150 %), natural scrolling and pointer speed for the touchpad and for mice. While you type, and
  for a second after your last letter (*Wait after typing*, 0.5 to 2 s), a built-in touchpad
  does nothing, so a resting palm can't click. One letter alone, or a shortcut with Ctrl, Alt or
  Super, doesn't turn it off. *Three-finger swipes*: left goes to the monitor's next workspace,
  right to the one before, up opens the window switcher. Applied with `xinput` at login, on Apply, and when one is plugged
  in or a system update makes X add it again (`dusk input` does it by hand).
- **Displays:** each connected monitor on or off, its resolution and refresh rate (*Best* is
  the one it prefers), where it sits next to the other one (left, right, above, or mirrored),
  and the main one; plus one **Scale** for text and apps (as Xft.dpi; apps opened after Apply
  follow it). *Detect* looks again after you plug one in. A changed setup asks **Keep these
  display settings?** and goes back by itself after 15 s, so a black screen fixes itself.
  Saved under `[displays]`; `dusk display` applies it (i3 runs it at login).
- **Fonts:** font and size; add fonts by dropping files or archives on the window (or typing a
  path); a list of the fonts you added, each with *Delete*.
- **Comfort:** easier to see, read and hit. *Size* makes the bar, popups, notifications, the level popup
  and the admin prompt larger (115, 130 or 150 %); a popup too tall for the screen, like the clock, gets
  as large as fits. *Stronger contrast* makes quiet text and edges brighter. *Less motion* stops
  sliders gliding and long titles scrolling. *Labels on the bar* come after half a second, at once or
  never. *Keep popups open*: a click outside doesn't close them, `Esc` or a click on the bar does.
  Settings itself, the lock screen, Notes, Music and Remote keep their size.
- **Notifications & sharing:** weather city and units, the Hijri date a day earlier or later, notifications on/off (with a test
  button), how long they stay, Do-Not-Disturb, the now-playing card, notification history,
  screen time, and LocalSend (receive, name, folder).
- **Sound:** the notification chime (falling notes when something's wrong), how loud it is and its file, the volume/brightness popup, slider sounds
  and the click sound.
- **Notes:** window or side panel, its width and opacity, and Claude in Notes.
- **Default apps:** which app opens what when you click a file or a link, in groups: Internet
  (web browser, email, torrents), Documents (PDF, Word, spreadsheets, presentations, e-books),
  Pictures, video and music, Text and code, Files and folders. Each list has the apps that say
  they can open it; *Other apps…* shows the rest, and *Automatic* leaves it to the system again.
  A choice is saved at once, in `~/.config/mimeapps.list`, which `xdg-open` and every app read
  (so no Apply, and Undo doesn't cover it). When an app can't open all of a kind's types, the
  others stay where they were, and the row says so. Terminal apps like Vim open from a file
  manager, but usually not from links in other apps.
- **Apps & icons:** GTK apps (file pickers, Firefox dialogs…) follow your dusk theme and accent through
  a generated layer in `~/.config/gtk-3.0/gtk.css` and `gtk-4.0/gtk.css` (your own rules there
  are kept); your installed icon themes as cards with sample icons; click one to use it.
  "Get more" downloads Papirus, Tela (incl. pink), Colloid, Qogir, Fluent, WhiteSur, Kora,
  Luv and Bibata cursors into `~/.local/share/icons`, with no password needed. Downloads can be
  paused or cancelled (nothing half-installed is left), and themes you installed can be
  deleted from their card (×) or with *Remove*. They apply live to running GTK apps through
  xsettingsd.
- **System:** what was detected, plus buttons for *Install / repair*, *Update login screen* and
  *Update binaries*. You type your password once, and the output streams into the window.
  *Auto-mount USB drives* (on by default): the bar mounts a USB stick or SD card as soon as it's
  plugged in, and at login, so file managers see it. *Mount internal drives at startup* (on):
  the other internal disks and partitions appear at `/mnt/<label>`; Windows, recovery, EFI and
  Linux system partitions never do (`dusk mounts --user you --dry-run` shows what it would do).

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
| `u` | undo the changes that aren't applied yet (again: bring them back) |
| `?` | every key |

## Quick settings

`mod+o`, or the sliders button on the bar, opens a panel on the right edge of the screen:

- **Tiles:** Wi-Fi, Bluetooth, Hotspot, Microphone, Do not disturb, Keep awake, Night light,
  Power saver, **LocalSend** (receiving on/off; its › opens the send popup, see
  [LocalSend](popups.md#localsend-share-with-phones)), and **NVIDIA card** on laptops that have one. That tile opens a page where you
  turn the card off or on (see [Turning the NVIDIA card off](power.md#turning-the-nvidia-card-off)). The
  first time, it asks for your password once.
- **Sliders:** volume and brightness (brightness only when there's a backlight). Drag them, scroll
  on them, or use `h` / `l`; a step glides to its new level (not in power saver).
- **Now playing** with ⏮ ⏯ ⏭, when something is playing.
- **Screenshot, Settings, Lock, Power** buttons.

Wi-Fi, Bluetooth and Hotspot have a **details page** inside the panel (the › on the tile):

- **Wi-Fi:** networks to join, with their signal in three arcs and a small lock when they need a password (it asks for it), and **Share** shows the
  connected network as a QR code that a phone camera can join.
- **Bluetooth:** devices to connect, disconnect or pair (it searches while the page is open).
- **Hotspot:** shares your Wi-Fi connection with other devices. Change its name and password,
  or show a QR code to join. You stay connected to your Wi-Fi: the hotspot runs beside it on
  a second, virtual interface (with `hostapd`, `dnsmasq` and an nftables NAT rule), on the same
  channel as your network. That needs root: the first time, the panel asks for your password,
  passes it to `sudo`, and installs a small helper (`/usr/local/lib/dusk/hotspot`) with a
  sudoers rule for just it, so it never asks again. It needs `hostapd` and `dnsmasq`
  (installed by Dusk; on older installs run `sudo pacman -S hostapd dnsmasq`).
  Some 5 GHz channels don't allow a hotspot (which ones depends on the country); the page says
  so, and a 2.4 GHz network or another channel on the router (often 149) works.
  While it's on, the page also shows who's connected and how much each has used:
  - **Pause a device:** `Enter` on it stops its internet and it stays connected; `Enter` again
    lets it go on.
  - **Lock:** nobody new can join, even with the password. The devices connected at that moment
    stay, and can leave and come back. Turning the hotspot off unlocks it.
  - **Data limit:** for all devices together, up and down, unlimited unless you set one. Drag the
    slider (or `h` / `l`, and `H` / `L` in small steps), or press `Enter` and type it ("5 GB",
    "500 MB", empty for none). At the limit the internet stops for everyone until you raise it.
    It counts from when you turn the hotspot on, and the limit is kept for next time.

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
- **Battery warnings** at 20 %, 10 % and 5 % while unplugged (the last two are urgent). A notification also says
  when the charger comes out or goes in.
- **Power saver** turns the compositor off, dims the screen to 40 % and picks the power-saver
  profile (if `power-profiles-daemon` is installed). It switches on by itself below 20 % (you
  choose the level) and off again when you plug in; switch it by hand from quick settings.
- **Dim before locking:** 10 s before the idle lock the screen fades out; touch anything and
  it comes back without locking.

## More than one monitor

Each monitor gets its own bar showing the workspaces that live on it (turn off
**Bar on every monitor** on the Top bar page for the primary one only). The wallpaper and lock screen
already cover every monitor.
