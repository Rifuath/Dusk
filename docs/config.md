# Config

[← The Dusk manual](README.md)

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
dim_inactive = 15    # darken windows you're not in, 0–40 % (0 = off; needs the compositor)

[panels]
weather_location = ""   # "" = from your IP
units = "c"
hijri = "calculated"    # Hijri months start as Umm al-Qura has them, or a day "earlier" / "later"
notifications = true
notify_timeout = 6
media_card = true
notify_volume = 100     # how loud the chime is, 0–100, at any main volume (never louder than it)
osd = true              # volume / brightness popup
volume_sound = true     # a tone for each volume / brightness step
click_tone = "ratchet"  # which one: ratchet, dial, watch, click
click_sound = ""        # your own instead (wav, ogg, flac); empty = click_tone
clipboard = true        # clipboard history (dusk-clip)
notify_history = true   # notification history (mod+g)
screen_time = true      # time in each app for Your day (mod+Shift+t); kept 14 days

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

[hotspot]
data_limit_mb = 0    # all devices together, each time it's on (1000 = 1 GB; 0 = no limit)

[comfort]
size = 100                  # the bar, popups and notifications, in percent (100 … 200)
contrast = false            # brighter quiet text and edges
keep_open = false           # a click outside doesn't close a popup
labels = "soon"             # the bar's labels: "off", "soon" (after 0.5 s) or "now"
less_motion = false         # sliders jump, long titles stand still

[touchpad]
tap_to_click = true
tap_buttons = "lrm"         # 2-finger tap = right, 3 = middle ("lmr" swaps them)
right_click = "corner"      # press the bottom right corner, or "fingers": press with two
disable_while_typing = true
typing_wait = 1.0           # … and this long after your last letter, in seconds (0.5 … 2)
natural_scroll = false
scroll_speed = 1.0          # two fingers: 0.3 … 1.5
swipes = true               # three fingers: left / right = workspace, up = window switcher
speed = 0.0                 # the pointer: -1.0 … 1.0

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
launchers = [["\U000F018D", "kitty"], ["\U000F0239", "firefox"], ["\U000F024B", "xdg-open ~"]]   # [glyph, command]

[wallpaper]
path = "~/Pictures/night.gif"
max_fps = 15
pause_on_battery = true
pause_when_covered = true

[keyboard]
layouts = ["us", "mv"]   # keyboard languages (X layout codes); the first at login

[displays]
scale = 0                 # whole-session scale in %, as Xft.dpi (0 leaves it alone)

[[displays.outputs]]      # one per monitor; monitors not listed are left as they are
name = "HDMI-1"           # as `xrandr` names it
on = true
mode = "2560x1440"        # empty: its preferred one
rate = "74.97"            # empty: the best for the mode
place = "right-of eDP-1"  # left-of, right-of, above, below, same-as; empty: anywhere
primary = true
```

After a hand edit, run `dusk configs` and then press `mod+Shift+r`.
