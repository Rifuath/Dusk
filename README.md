# dusk

A compact, low-power i3 desktop for Arch Linux, written in Rust. The colours are Catppuccin
Mocha with the backgrounds 30% darker.

![desktop](docs/desktop.png)

| Dusk Settings | Lock screen |
|---|---|
| ![settings](docs/settings.png) | ![lock](docs/lock.png) |

| Pickers | Launcher |
|---|---|
| ![power + calendar](docs/power-calendar.png) | ![launcher](docs/launcher.png) |

Everything is native Rust on X11: no JavaScript, no Electron, no GTK/Qt, and no compositor.

| Binary | What it is |
|---|---|
| `dusk` | **Dusk Settings** window (run `dusk` or press `mod+comma`), plus the command-line installer |
| `dusk-bar` | 22 px top bar: workspaces, clock, CPU/RAM, Bluetooth, volume, Wi-Fi, battery, power |
| `dusk-pick` | Popup pickers: apps, Wi-Fi (with password prompt), Bluetooth, audio, power, calendar |
| `dusk-wall` | Animated GIF wallpaper (or a static png/jpg) |
| `dusk-greet` | Login screen for greetd, drawn on the text console |
| `dusk-lock` | Lock screen: clock, avatar, quiet password dots (no ring); checks your password through PAM |

## Install (fresh Arch)

```sh
git clone https://github.com/YOUR_NAME/dusk && cd dusk
./bootstrap.sh
```

`bootstrap.sh` installs Rust, builds in release mode and runs `dusk install`. That:

1. Detects the machine: VM or not, NVIDIA GPU, battery, Bluetooth, current login manager.
2. Installs packages with `pacman --needed`: i3, kitty, the JetBrainsMono Nerd Font,
   PipeWire, NetworkManager, greetd, and others.
3. Copies the binaries to `/usr/local/bin`.
4. Writes `~/.config/i3/config`, `~/.config/kitty/kitty.conf`, `~/.xinitrc` and
   `~/.config/dusk/config.toml`. Any existing file is backed up as `*.bak-<time>`.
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
dusk palette                              # print the colours
```

## Dusk Settings

Run `dusk` with no arguments, or press `mod+comma`. Change things, then press **Apply** (or
Ctrl+S). Your config is saved, the i3 and kitty configs are regenerated, and the running session
reloads in place.

- **Appearance:** accent colour (14 Mocha colours), background darkness, gaps, borders,
  and a live preview.
- **Top bar:** position, height, clock format, refresh interval, and which modules show, in what order.
- **Wallpaper:** pick a GIF/PNG/JPG with the built-in browser, fill or fit, frame-rate cap, pause rules.
- **Lock screen:** dusk-lock or plain i3lock (no ring), idle timeout, blurred wallpaper, preview button.
- **Keyboard & apps:** modifier key, terminal, font and size, and a shortcut cheat sheet.
- **System:** what was detected, plus buttons for *Install / repair*, *Update login screen* and
  *Update binaries*. You type your password once, and the output streams into the window.

## Keys

| Key | Action |
|---|---|
| `mod+Enter` | kitty |
| `mod+d` / `mod+space` | app launcher (type to search; Enter runs it, or runs what you typed) |
| `mod+Shift+n` | Wi-Fi picker |
| `mod+Shift+b` | Bluetooth picker |
| `mod+Shift+a` | audio output/input picker (←/→ changes volume) |
| `mod+c` | calendar (Enter copies the date) |
| `mod+Escape` / `mod+Shift+e` | power menu (press Enter twice for log out, reboot, shut down) |
| `mod+Shift+x` | lock the screen |
| `mod+comma` | Dusk Settings |
| `mod+q` | close window |
| `mod+h/j/k/l` or arrows | focus; add Shift to move |
| `mod+1…0` | workspaces |
| `mod+r` | resize mode |

Bar: click the clock, Wi-Fi, Bluetooth, volume or power module to open its picker.
Scroll on volume to change it, right-click to mute, scroll on workspaces to switch.

## Config

Everything in Dusk Settings is stored in `~/.config/dusk/config.toml`. Every key is optional.
You can edit it by hand too:

```toml
darken = 0.30
accent = "mauve"
font = "JetBrainsMono Nerd Font 9"
terminal = "kitty"

[i3]
modkey = "auto"      # auto | super | alt
gaps = 5
border = 2

[lock]
style = "dusk"       # dusk | i3lock
idle_minutes = 10
show_wallpaper = true

[bar]
height = 22
position = "top"
right = ["cpu", "mem", "bluetooth", "volume", "wifi", "battery", "power"]

[wallpaper]
path = "~/Pictures/night.gif"
max_fps = 15
pause_on_battery = true
pause_when_covered = true
```

After a hand edit, run `dusk configs` and then press `mod+Shift+r`.

## Why it's low power

- **No compositor and no GPU rendering.** The bar and pickers draw with cairo on the CPU,
  and only when a value changes.
- **No busy loops.** The clock wakes once a minute. Workspaces come from i3 events and
  volume from PipeWire events. CPU/RAM are read every 5 s, Wi-Fi/battery every 20 s.
  When idle, `dusk-bar` uses about 15 MB of RAM and almost no CPU (it measured 0 CPU ticks
  over 20 s in testing).
- **Pickers are short-lived processes.** They exit when you close them, so they cost nothing.
- **The GIF wallpaper does all its work up front.** Every frame is scaled once at start-up and
  stored on the X server, so showing a frame is just a background swap. Frames are merged to
  stay under `max_fps`, which keeps the animation's speed. The animation stops completely
  (zero wake-ups) while any window covers the workspace, while on battery, or while the
  screen is blanked.
- **kitty:** no cursor blinking, synced to vblank.
- **The lock screen draws only when something changes**, and its clock wakes once a minute.
- **The login screen is text-mode.** No X server or GPU is started just to log in.
- **Laptops:** TLP, plus NVIDIA RTD3 so the dGPU is fully off unless you `prime-run` something.

## In a VirtualBox VM

- The setup detects VirtualBox and adds guest utils plus `VBoxClient-all` (clipboard, auto-resize).
- `mod` defaults to Alt because Windows grabs the Super key.
- kitty needs OpenGL. Without 3D acceleration it uses Mesa's software renderer, which works
  but costs some CPU. Use `--terminal xterm` if you'd rather avoid that.

## Layout

```
crates/core    theme (Mocha + darken), config, i3 IPC, X11/cairo/pango helpers, sysfs readers
crates/bar     dusk-bar
crates/pick    dusk-pick (list UI + sources + calendar)
crates/wall    dusk-wall
crates/greet   dusk-greet (greetd IPC + console UI)
crates/lock    dusk-lock (X11 lock screen + small PAM binding)
crates/setup   dusk (Settings GUI + installer)
templates/     i3, kitty, xinitrc, greetd, dusk.toml — rendered with the palette
```

To build: `cargo build --release`. Needs `cairo`, `pango` and `pam` (plus `pkgconf`).
No clang/bindgen is needed: the PAM binding is hand-written in `crates/lock/src/pam.rs`.

## License

MIT
