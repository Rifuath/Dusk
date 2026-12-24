# The Dusk manual

[← Back to the README](../README.md)

## Pages

- **[Install](install.md)**: installing on a fresh Arch, the installer's flags, and running in a VM.
- **[Settings and quick settings](settings.md)**: Dusk Settings, the quick settings panel, night light and power, more than one monitor.
- **[Launcher and popups](popups.md)**: the launcher, clipboard, emoji, window switcher, tray, updates, packages, passwords, admin prompts, LocalSend.
- **[Contexts, sessions and Notes](contexts-and-notes.md)**: sessions for classes and work, the schedule picker, Notes with vim keys, and Claude.
- **[Lock and login screens](lock-and-login.md)**: the lock screen and the login screen (greetd).
- **[Keys](keys.md)**: every keyboard shortcut.
- **[Config](config.md)**: `~/.config/dusk/config.toml`, every setting.
- **[Power](power.md)**: why it's low power, turning the NVIDIA card off, fans and power on MSI laptops.
- **[Development](development.md)**: how the code is laid out.
- **[Changelog](../CHANGELOG.md)**: what changed in each version. Notes has [its own](../apps/notes/CHANGELOG.md), and so have [Music](../apps/music/CHANGELOG.md) and [Remote](../apps/remote/CHANGELOG.md).

## What's in it

| Binary | What it is |
|---|---|
| `dusk` | **Dusk Settings** window (run `dusk` or press `mod+comma`), plus the command-line installer |
| `dusk-bar` | Top bar: logo, launcher icons, keep-awake button, media controls, workspaces, CPU/RAM/disk, USB drives, **updates** (how many, and Arch news), **tray** (one icon for the apps running in the background; `mod+t` lists them with their menus), volume, brightness, battery, Bluetooth, Wi-Fi, clock, power. CPU/RAM/disk stay in the middle of the screen, with the workspaces beside them; when the left side fills up, long reminders and the song title get shorter first, and the pause button always stays. Two styles: **calm** (one icon colour, a status pill) or **colourful** (two-tone pills) |
| `dusk-pick` | Popups: **quick settings** (toggles, sliders, now playing — vim keys), **app launcher** (real app icons, vim keys with `/` to search, run on the NVIDIA card, calculator and unit conversion), **window switcher**, **clipboard history**, **notification history**, **dropdown terminal**, **emoji**, **clock** (big clock, calendar, weather), Wi-Fi, Bluetooth, audio, power, **screenshot** (screen, area, 5 s / 10 s delay), **eyedropper** (click any pixel, its hex code is copied), **everything in Dusk** (`mod+slash`: every popup by a letter, every keyboard shortcut), **LocalSend** send popup, **tray** apps, **passwords** (Bitwarden), **packages** (search, install, uninstall, waiting updates), **fans & power** (MSI), **storage** (clean up, what takes the space, big files), **system monitor** (CPU, memory, GPU, network graphs and the apps using them), **now** (timers, reminders and what's running), **your day** (screen time by context), **the shelf** (files you're carrying somewhere), **contexts** (sessions for classes and work: new downloads and screenshots moved into the day's folder, a PDF at the end), the **file and folder picker** apps open through `zenity` |
| `dusk-notes` | **Notes**: Markdown with vim keys, kept with your class days; #tags, pictures, tables, tick boxes, LaTeX formulas, a mind map of any note, and what's coming up (dates from any note); Claude reads a class's files and writes a summary, key points, revision questions and the dates it found |
| `dusk-music` | **Music**: a popup with vim keys for your files, radio and the sound of videos; a queue, repeat (one, all, a part), sleep timer, start and stop at a time. mpv plays, also with the popup closed |
| `dusk-remote` | **Remote**: your other computers on Tailscale; Enter opens the screen of one that runs [TailRemote](https://tailremote.com), and wakes it first when it's asleep |
| `dusk-notify` | Notifications (app icons, pictures, action buttons, hover-to-pause, a history of everything it showed) and a **now playing** card with ⏮ ⏯ ⏭ for browsers, Spotify, mpv… |
| `dusk-osd` | Volume / brightness popup while you press the media keys: icon, bar, percent; also fades the screen before it locks |
| `dusk-clip` | Remembers what you copy (text and images) for the clipboard history picker; sleeps until the clipboard changes |
| `dusk-pkg` | Installs and removes packages in the background for the Packages popup, and asks you when pacman or yay have a question |
| `dusk-pinentry` | The master-password prompt for the password vault (and anything else that asks through pinentry) |
| `dusk-auth` | The password prompt when an app needs admin rights (a polkit agent): what's asking, the command, your password |
| `dusk-send` | **LocalSend**: phones and PCs nearby can send you files (you Accept in a notification; they land in Downloads sorted by kind), and you send to them from a popup or `dusk-send FILE…` |
| `dusk-wall` | Animated GIF wallpaper (or a static png/jpg), light enough to leave on |
| `dusk-greet` | Login screen for greetd: the lock screen's look on a display of its own (your wallpaper, picture and name, accent password field, Sleep / Restart / Shut Down), or the text console; falls back to the text one if the display can't start |
| `dusk-lock` | Lock screen laid out like a Mac's: your wallpaper, round profile picture and name in the middle, a status line top-right, a password field that shakes when wrong, now playing; checks your password through PAM |
