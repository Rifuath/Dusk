# Lock and login screens

[← The Dusk manual](README.md)

## Lock and login screens

- **dusk-lock** is laid out like a Mac's: your wallpaper as it is (only a little darker, or
  blurred: Settings → Lock screen → Blur the wallpaper; or a picture of its own: Settings →
  Wallpaper → Lock screen picture, handy when the desktop has a video or a busy animation), your
  profile picture (Settings → Lock screen → Choose…: cropped to a square, made round, saved as
  `~/.face`, or your initial when there's none) and name in the middle with "Enter Password"
  under it, and a small status line in the top-right corner: keyboard layout, battery, Wi-Fi,
  date and time (12- or 24-hour, like your bar). Start typing and a frosted password field
  with dots and a round → appears; a wrong password shakes it. While Caps Lock is on, a tag
  under the field says so (the login screen too). A **now playing** card near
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
