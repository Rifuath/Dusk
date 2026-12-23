# Changelog

What changed in each version of Dusk, newest first.

| Version | What changed |
|---|---|
| 1.8.0 | The clock panel has two tabs, `Tab` or a click between them: *Calendar* as before, and *Hijri*, the Hijri month with the moon under it: how it looks on the day you’re on, when it’s full and new, when the next month starts about, and the whole month round the Earth. `[` `]` `g` `G` go by the Hijri month there |
| 1.7.0 | Settings › Notifications & sharing has *Hijri date*: a day earlier, as calculated, or a day later, for when the moon is announced a day off from the calculation. The clock panel follows it |
| 1.6.0 | The clock panel’s month shows two more calendars: the Hijri day is under each date (a new month by its name), and a line under the days is the nakaiy they’re in, yellow in Iruvai and teal in Hulhangu, bright for the one you’re on. Under the month, the lit day in all three: “14 Rajab 1448”, “Furahalha · day 1 of 14”. Hijri dates follow Umm al-Qura, 1979 to 2077 |
| 1.5.0 | / in the system monitor finds an app by name, among all that are running: Enter keeps what was found, Esc shows every app again |
| 1.4.0 | Enter in the system monitor goes to the app’s window, on whichever workspace it is; a second click does too. The key line says so, or that the app runs in the background. b still opens btop |
| 1.3.0 | The system monitor finishes the job when you quit an app: it says how many processes that is and how much memory it frees, and when the app is still there after 3 seconds, x once more forces it (Esc leaves it). Only the processes that were asked are forced, never one started since |
| 1.2.0 | A new system monitor (mod+m): CPU, memory, graphics and network are four tiles, the chosen one gets a big graph, and one list has every app with what it uses of all four; before, each had its own three apps. The lit app’s part of the graph is filled in. New: the temperature, each CPU thread, what the battery gives, cache, swap, and a line that says what’s wrong and which app uses the most. Clicking memory on the bar opens it on memory. The list no longer jumps while you move in it |
| 1.1.1 | The system monitor no longer counts memory twice: what an app’s processes share with each other is divided among them. An app with many processes, such as a browser, showed too much |
| 1.1.0 | Drag files out of the shelf into another app: the tile you grab, or all the marked ones when it’s one of them. The app gets a copy and the files stay on the shelf; Esc, or letting go where nothing takes files, brings the shelf back. A tile is marked when the button is let go, not when it’s pressed |
| 1.0.2 | CPU, memory and disk are in the exact middle of the bar, with the workspaces to their left; before, the workspaces were in the middle. Without them in the centre the workspaces take the middle again |
| 1.0.1 | The bar shows one timer and one reminder at most, the one that rang or ends first, with a number for the others: “4:12 Tea +2”. Files on their way and package jobs always keep their own chip; before, they could disappear behind the timers |
| 1.0.0 | Music and a browser never play together, also with several tabs playing: a browser shows only one of its tabs to other programs, so Dusk now listens whether a paused one can still be heard and pauses its other tabs too, in any browser. Tabs of one browser may still play together. The play key brings back the last one |
| 0.100.0 | The now-playing card has a line for what was paused when this one started, “Paused · Weightless”, with a button that plays it again: the two swap. With the keyboard (mod+g) h and l reach it too |
| 0.99.0 | One thing plays at a time: a song or video that starts pauses the one before (Music, a browser, any player). The bar, the card and the lock screen stay on the one playing. Two tabs in Firefox need Firefox's own switch, see docs/popups.md |
| 0.98.2 | The media keys, the bar's buttons, quick settings and the lock screen all go to the player the bar shows: the last one you started or paused. Before, they took the first by name, so a paused video in Firefox came before the song playing in Music (the keys need i3.conf rendered again by setup) |
| 0.98.1 | The now-playing card no longer comes back when you pause and play the same song or video, also when something else played in between. A new one shows it as before. With two of the same player open, its buttons reach the right one |
| 0.98.0 | A notification when the charger comes out: “On battery” with the level, and that Eco mode came on when your laptop switches to it (one notification instead of the separate Eco one). It has the sound for things that are wrong |
| 0.97.0 | Notifications: two falling notes instead of the chime when something's wrong: an error, a low battery (the laptop's or your earbuds'), Bluetooth disconnecting, anything urgent, and apps that ask for it (`sound-name`). Same switch and volume as the chime |
| 0.96.2 | Timers and reminders ring no louder than at 100 %, also when the main volume is higher |
| 0.96.1 | The song title stays on the bar beside a long reminder: the reminder gets shorter first, then the title (down to 12 letters, scrolling), then previous and next go. The pause button always stays. A timer that rang drops “: time is up” when it's tight, and a long name can't push “in 5 min” out any more |
| 0.96.0 | The networks in the Wi-Fi popup have the bar's icon too: three arcs for the signal, and a small lock on the ones that ask for a password |
| 0.95.0 | The lock and login screens have the bar's Wi-Fi icon: three arcs that show the signal, crossed out when not connected |
| 0.94.0 | The bar's Wi-Fi icon has three arcs that show the signal, like bars: one is weak, two is medium, three is strong. It's crossed out when Wi-Fi is off or not connected |
| 0.93.0 | Notifications have their own volume: a slider first in the audio popup and in Settings → Sound (`notify_volume`). The chime is as loud as that at any main volume, never louder than it, and plays once when you let go |
| 0.92.0 | The bar makes room: the workspaces stay in the exact middle of the screen, and the song title uses what's left beside them (up to 48 characters). When the left side fills up, the title gets shorter and then goes, then a timer's words (its countdown stays), then long names end in “…” |
| 0.91.0 | Volume per app: the audio popup lists what's playing, each app with its own slider from 0 to 100 % of the main volume, remembered for the next time it plays |
| 0.90.0 | The volume and brightness icons move with the level: the speaker's waves open and close and mute draws a line across it; the sun's rays grow and it turns like a gear |
| 0.89.0 | Sliders are smooth: the knob stays exactly under the mouse, keys and wheel glide to the new level, the screen fades between brightness steps, and the slider in the audio popup can be dragged |
| 0.88.0 | The slider tone is Dusk's own: a gear ratchet, or a dial or watch (Settings → Sound), rising a little with the level and equally loud at any volume instead of growing with it |
| 0.87.0 | Volume and brightness change over connections that stay open instead of starting `wpctl`, `brightnessctl` and `pkill` for each step, so sliders keep up with the mouse; the brightness on the bar shows the same popup as the keys and can no longer reach black |
| 0.86.1 | Bar: the running session stays, by its name, beside a timer or whatever else runs, instead of making way for it |
| 0.86.0 | Update runs in the Packages popup's own terminal, like an install, not in a terminal window |
| 0.85.1 | The Packages terminal follows your keys and pacman's questions as they happen; a yes or no is one key or a button, other questions get a field, and the file being fetched stays pinned at the bottom |
| 0.85.0 | Your day shows the day as a strip and each app with a ring in the colour of its context |
| 0.84.0 | Shelf is a grid with thumbnails of pictures and icons for the rest; the × on the tile under the pointer takes off that one |
| 0.83.0 | Contexts on one screen: the running session is a card with its time left, Folder, Switch and End; then your contexts and the next classes on a timeline, as This week is |
| 0.82.0 | Bar: the pill at the left shows where you are and the next class quietly; what runs gets a ring and bold time, up to two more as chips; what rang has a snooze button |
| 0.81.0 | Now: what rang is snoozed with 1, 2 or 3 (in 5 min, in 1 hour, this time tomorrow), on its card too; e edits a timer or reminder where it is |
| 0.80.0 | Now (mod+z): the day as a strip with today's timers, reminders and classes on it; what rang is a card with its buttons; everything else one timeline, with a ring for how far it is |
| 0.79.1 | Packages and Storage: the keyboard goes to the password prompt, and comes back after Allow, without a visible lag |
| 0.79.0 | Packages: an install that can only fail doesn't start. Another package manager running, or no internet, says so instead; a lock left over from a cut-off install can be cleared (c). A failed job stays on the Activity card with its terminal, l full log and r retry; when signatures couldn't be checked, k updates the keyring and tries again |
| 0.78.0 | Packages: the running job's terminal is in Activity. You see what pacman and yay print and answer their questions there yourself (i to type, it starts typing by itself when one waits, Esc stops); the separate question popups are gone. With the popup closed, a notification says a job is waiting for you and opens it |
| 0.77.1 | Icons: apps that put their icon in your home folder (like Arke, in ~/.local/share/icons) show it in the launcher, notifications and tray instead of a plain glyph |
| 0.77.0 | Drives: phones and cameras show on the bar next to USB drives, with their own icons. A phone on File transfer (or in photo mode) mounts when plugged in, like a stick; click opens it, right-click ejects. If it is locked, the notification says to unlock it and choose File transfer. Install adds gvfs-mtp and gvfs-gphoto2, which open them. |
| 0.76.0 | Drives: the other internal disks mount at startup at /mnt/&lt;label&gt;, in the background (dusk-mounts.service, set up by install). Never Windows (looked for once per partition, then remembered), recovery, EFI, swap or Linux system partitions, nor anything in /etc/fstab. One that won't mount (Windows Fast Startup) is named in a notification at login. Settings › System › Mount internal drives at startup turns it off |
| 0.75.0 | Updates: after a kernel upgrade the bar says once, in a notification, to restart when you can (new drivers, like USB drives, need it); its Restart button opens the power menu |
| 0.74.0 | Install: Thunar is no longer installed, and Dusk no longer adds its right-click actions. The folder launcher on the bar opens your default file manager (`xdg-open ~`); a launcher that was exactly `thunar` becomes that. Thunar already installed stays (`sudo pacman -Rns thunar` removes it) |
| 0.73.0 | Drives: the bar mounts a USB stick or SD card as soon as it's plugged in, and ones already in at login, so file managers like Arke see it (one "connected · mounted at" notification). Settings › System › Auto-mount USB drives turns it off |
| 0.72.2 | Sessions: files saved in a subfolder of Downloads, Desktop, Documents, Pictures, Videos or Music move too, into the same subfolder of the day's folder; a folder made during the session goes once emptied. Hidden folders and projects (a folder holding .git) are never touched |
| 0.72.1 | Settings › Displays: the Refresh rate row shows with the Best resolution too (it lists that resolution's rates) |
| 0.72.0 | Settings › Displays: monitors on or off, resolution, refresh rate, place and the main one, and a scale for the session. A changed setup asks to be kept and goes back by itself after 15 s; after Apply the bar and wallpaper follow the new layout |
| 0.71.0 | Displays: a [displays] config section and `dusk display`, run at login and on i3 restart: monitors on or off, resolution, refresh rate, place, the main one (one xrandr call) and a session scale (Xft.dpi). Monitors it doesn't name are left alone, and it never turns every monitor off (needs i3.conf rendered again by setup) |
| 0.70.0 | Settings: Panels & alerts is now three pages: Notifications & sharing (weather, notifications, screen time, LocalSend, and a new Now-playing card switch), Sound (chimes, clicks, the volume popup) and Notes |
| 0.69.0 | Settings: Wallpaper › Memory for animation (64–1024 MB); Top bar › how often CPU/memory and Wi-Fi/battery/Bluetooth refresh |
| 0.68.0 | Settings › Night & power: Eco on battery, on MSI laptops with msi-ec (it was only in quick settings) |
| 0.67.0 | Settings › Top bar: pick the logo (Arch, Linux or a moon), and Bar on every monitor (off: only the main one) |
| 0.66.0 | Settings: Apply restarts only what a change needs. i3 restarts only when its config changed; otherwise just the bar, wallpaper, notifications, pointer settings, picom or kitty that read the changed setting, so most changes no longer make the bar and wallpaper blink |
| 0.65.0 | Keys: a Super shortcut pressed while a popup has the keyboard now works (it used to do nothing): the popup closes and the shortcut runs, and the popup's own key closes it. Print and Super+G keep the popup open, as before |
| 0.64.0 | Keys: Super+N shows or hides Notes (was Super+Y, now free); Super+G answers the notification on screen, or opens the notification history when none is showing (was Super+N). docs/keys.md: the table is whole again (needs i3.conf rendered again by setup) |
| 0.63.0 | Media keys: play / pause, next and previous control whatever is playing (Music, a browser, …) through playerctl (needs i3.conf rendered again by setup) |
| 0.62.2 | Print: taking a screenshot while a popup is open (quick settings, calendar, …) no longer closes that popup; it comes back once the shot is done |
| 0.62.1 | Caps Lock card: shows inside popups too (they hold the keyboard, so the i3 key binding never ran); the main bar now watches Caps Lock itself. Setup drops the old i3 line |
| 0.62.0 | Notifications: a short chime when one pops up (not in Do not disturb, on the lock screen, for an update of the same one, or when the app asks for quiet; timers keep their own ring). Settings › Panels & alerts: on/off and your own sound file |
| 0.61.0 | Caps Lock: pressing it shows a small On / Off card at the bottom middle, like the keyboard language one (needs i3.conf rendered again by setup) |
| 0.60.5 | Bar: a scrolling song title repaints only its own strip each frame, not the whole bar (was about 9% CPU for the bar and 5% for Xorg while music played) |
| 0.60.4 | Bar, notifications and lock screen: their playerctl and pactl helpers now stop when they do; before, every restart left them running (about 10 MiB each, hundreds of MiB after a day) |
| 0.60.3 | Quick settings: the Fans tile turns Cooler Boost on, and off with the fans back to Auto; it no longer changes the performance mode (pick that on the Fans page) |
| 0.60.2 | Quick settings: the now-playing card shows the song's cover art in place of the music icon (any player that gives one, Dusk Music included) |
| 0.60.1 | Now playing: Dusk Music cover art shows on the notification toast and lock screen (cached covers without a file extension now decode by content, WebP covers decode too, and late art updates refresh the visible toast) |
| 0.60.0 | Packages: while a job runs, each package downloading, installing or building has its own row and bar (up to 5, then "and N more"), and the main percent is the overall one, so it no longer jumps between files |
| 0.59.3 | Quick settings: joining a Wi-Fi network from its page shows Share under it straight away, and the page and the tile say it is connected without reopening |
| 0.59.2 | Super+G and Print work while a popup holds the keyboard: the popup lets go, the notifications or the screenshot take over, and the popup gets its keys back after (so a popup can be in a screenshot) |
| 0.59.1 | Setup installs Music's logo, and its launcher entry uses it |
| 0.59.0 | Music can be your default music app: it's in Default apps and file managers' Open with, and plays the songs you open (Music 0.3.0) |
| 0.58.1 | The now-playing notification and the lock screen show the cover for Dusk Music too, not only for browsers |
| 0.58.0 | Quick settings: the music card shows how far in you are, with the time and length; the played part waves while it plays; `H`/`L` on the music buttons seek 10 s back or on, and a click on the line goes there |
| 0.57.0 | Bar: a long song title scrolls round end to end while it plays, in a fixed room so the bar doesn't jump; paused, it ends in … |
| 0.56.3 | LocalSend: sending a big file shows how far it is as it goes (percent, size sent, speed, time left) on the bar and in the notification, and no longer loads the whole file into memory first |
| 0.56.2 | Wi-Fi: Share shows as soon as you connect, not only after opening the popup again; networks that need a password show the signal icon with a lock under it instead of a separate lock |
| 0.56.1 | Lock screen: the volume and brightness keys work, with their card on top |
| 0.56.0 | The shelf (`mod+Shift+f`): files you're carrying somewhere, dropped on the bar, kept from Thunar or the file picker, then moved into the session's folder, sent or copied. Wi-Fi: Share sits right under the network you're on, and networks that need a password show a lock. Login screen: the volume and brightness keys work, and your picture is centred in its circle (the lock screen too). Notes 1.1.0: headings hide their `#`s until you're on the line, folders in Normal (`f`), and `:q` hides Notes when the list is hidden |
| 0.55.1 | Storage: Rust build files open by project (`l`), so each one's test builds or release build can be ticked on its own; the bar's free space is in GB like Storage and file managers (it showed less after a clean); Wi-Fi on the bar shows as soon as it connects, also right after waking up |
| 0.55.0 | Now (`mod+z`): timers and reminders written like you say them (“tea in 5 min”, “call mum 6pm”, “focus 25”), with transfers, installs and today's classes in one list; the context on the bar shows the most urgent one while it runs, and it rings when it's time. Your day (`mod+Shift+t`): the time in each app by context, for today and the last 7 days, kept only on this computer and off in Settings if you like. Music (`mod+Shift+m`): your files, radio and the sound of videos, with a queue, sleep timer and schedule. Settings and Notes show their own logo |
| 0.54.0 | Hotspot: see who's connected and pause a device's internet, lock it so nobody new can join, set a data limit for all devices together, and it says when your Wi-Fi's channel doesn't allow a hotspot; notification history shows the files you received with LocalSend, with Open the folder; notifications answer to keys (mod+g); battery and power notifications use Dusk's own icons |
| 0.53.0 | Settings has a Default apps page: choose which app opens web pages, documents, pictures, video, music, text, folders and archives |
| 0.52.0 | Packages and Updates are one popup with four views; every question pacman or yay asks comes to you, with what it is about to do; the logo on the bar is centred |
| 0.51.0 | A new look for every popup, notification and window (the bar stays): clearer text and cards, one header and one key line that says what Enter will do; `?` lists every key; removing things can be undone with `u` (clipboard, Notes); empty and failed lists say what to do next; Settings counts your changes and can undo them |
| 0.50.7 | Lock screen: more room between your name and the password field |
| 0.50.6 | Packages: every question a job waits on comes up as a popup |
| 0.50.5 | Settings: choosing a wallpaper sets it at once |
| 0.50.4 | Boot menu: Arch logo alone, #0d0f12 background, no BootNext entries, one Windows entry |
| 0.50.3 | Boot menu lit row as Catppuccin's |
| 0.50.2 | Boot menu in the Catppuccin GRUB layout with the Arch logo and Unifont |
| 0.50.1 | Boot menu fixed (nothing covers the entries), `dusk grub off` to undo, GRUB only with `--grub` |
| 0.50.0 | A better clock panel: drawn weather pictures, hours and three days, a calendar walked with vim keys; Mod+C opens it top right |
| 0.49.0 | The boot menu in Catppuccin Mocha with icons (GRUB only; `dusk grub`) |
| 0.48.0 | Launcher: star apps into a Starred tab, hide the ones you never use (a Hidden tab brings them back); search still finds every app |
| 0.47.1 | A toast at the bottom middle says which keyboard language you switched to |
| 0.47.0 | A file and folder picker of its own for apps that call zenity (Choose a folder, Open, Save as), with nothing extra to install |
| 0.46.2 | The wallpaper watches for 15 s after login and puts the picture back if something clears it |
| 0.46.1 | The wallpaper tries again if it fails at login, and logs why |
| 0.46.0 | Dim the windows you are not in (Settings › Appearance); the password popup in the middle, with everything but the bar dimmed behind it |
| 0.45.0 | Keyboard languages: pick them in Settings (English first, at login), switch from the bar or with mod+Ctrl+Space, `dusk kb`; the lock screen takes your password in the first |
| 0.44.0 | Notes: revise with flashcards (R): the questions in your notes as cards, Space shows the answer, l knew it / h again, each card spaced out over days |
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
