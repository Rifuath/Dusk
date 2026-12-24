# dusk

A compact, low-power i3 desktop for Arch Linux, written in Rust. Two colour themes:
**Manhattan** (slate with mint, pink and lavender, the default) and **Catppuccin Mocha**.

**Version 1.29.0** · [github.com/Rifuath/Dusk](https://github.com/Rifuath/Dusk) · MIT

![desktop](docs/desktop.jpg)

| Notes (Super+N), as a see-through side panel | Contexts and sessions (Super+X) |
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
apps (file pickers, Firefox dialogs…) are themed to match: dark, in your dusk colours and accent.

**What you get:** a top bar, an app launcher, quick settings, notifications with a now-playing
card, a lock and login screen, a clipboard history, a screenshot tool, a password vault, file
sharing with phones (LocalSend), **contexts** (sessions for classes and work that sort new
downloads and screenshots into the day's folder) and **Notes** (Markdown with vim keys, with
Claude to sum up a class). Every popup works with vim keys and the mouse. Every program is
listed in the [manual](docs/README.md#whats-in-it).

## Install

On a fresh Arch:

```sh
git clone https://github.com/Rifuath/Dusk.git && cd Dusk
./bootstrap.sh
```

It installs Rust and the packages, builds Dusk, writes the configs (backing up what's there) and
asks before it swaps your login manager. Flags, each step, and VMs: [Install](docs/install.md).

## The main keys

| Key | Action |
|---|---|
| `mod+d` | app launcher |
| `mod+o` | quick settings |
| `mod+x` | contexts and sessions |
| `mod+Shift+f` | the shelf: files you're carrying somewhere |
| `mod+Shift+t` | your day: screen time by context |
| `mod+z` | now: timers, reminders and what's running |
| `mod+n` | Notes: show or hide |
| `mod+Shift+m` | Music |
| `mod+Shift+o` | Remote: your other PCs' screens (if you chose it when installing) |
| `mod+Tab` | window switcher |
| `mod+Shift+v` | clipboard history |
| `mod+g` | notifications: answer the one on screen with keys, or else the history |
| `mod+grave` | dropdown terminal |
| `mod+comma` | Dusk Settings |
| `Print` | screenshot |
| `mod+slash` | every popup and every shortcut |

All of them: [Keys](docs/keys.md).

## Manual

- [Install](docs/install.md): installing on a fresh Arch, the installer's flags, and running in a VM.
- [Settings and quick settings](docs/settings.md): Dusk Settings, the quick settings panel, night light and power, more than one monitor.
- [Launcher and popups](docs/popups.md): the launcher, clipboard, emoji, window switcher, tray, updates, packages, passwords, admin prompts, LocalSend.
- [Contexts, sessions and Notes](docs/contexts-and-notes.md): sessions for classes and work, the schedule picker, Notes with vim keys, and Claude.
- [Lock and login screens](docs/lock-and-login.md): the lock screen and the login screen (greetd).
- [Keys](docs/keys.md): every keyboard shortcut.
- [Config](docs/config.md): `~/.config/dusk/config.toml`, every setting.
- [Power](docs/power.md): why it's low power, turning the NVIDIA card off, fans and power on MSI laptops.
- [Development](docs/development.md): how the code is laid out.
- [Changelog](CHANGELOG.md): what changed in each version.

## License

MIT
