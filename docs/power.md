# Power

[← The Dusk manual](README.md)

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
  on screen. The wind on its Nakaiy tab drifts at 15 pictures a second, redrawing only the globe
  (2.2 % of one core, against 0.7 % for the Calendar tab), and stands still in power saver. Media and notifications are event-driven: playerctl and D-Bus push changes. Weather is fetched from wttr.in when you open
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
  One opened from another (`Ctrl+L`, `Super+/`) goes on in the same process, with the fonts it has
  already loaded.
  The clipboard recorder sleeps until X reports a new copy, and night light / battery checks ride
  on the bar's once-a-minute wake-up.
  The volume/brightness popup is the same: it only exists for 1.5 s after a key press. While
  it's up it makes the changes itself, over one connection to PipeWire and one to logind; so do
  the sliders while their popup is open. No program is started for a step (`wpctl` alone took
  ~9 ms each time).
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

## Fans and power (MSI laptops)

On an MSI laptop quick settings has a **Fans** tile: Enter turns **Cooler Boost** on (fans at
full speed, nothing else changes) and off (the fans go back to Auto), and its › opens **Fans & power**:

- CPU and GPU temperature and fan speed, live
- **Performance:** Eco, Comfort, Sport, Turbo, and **Eco on battery** (switches to Eco when
  the charger comes out, back to your mode when it goes in; the “On battery” notification says so)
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
