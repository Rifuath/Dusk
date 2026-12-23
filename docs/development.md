# Development

[← The Dusk manual](README.md)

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
crates/setup   dusk (Settings GUI + installer)
apps/notes     dusk-notes (vim editor, Markdown styling, tables, LaTeX through RaTeX, mind map,
               Claude through the claude CLI); it has its own version and CHANGELOG.md
apps/music     dusk-music (popup over mpv's JSON socket; systemd user timers for the schedule); its own
               version and CHANGELOG.md too
apps/remote    dusk-remote (popup over `tailscale status` and TailRemote's status page; sends the wake
               signal itself); its own version and CHANGELOG.md too
templates/     i3, kitty, zsh, picom, btop, xinitrc, greetd — rendered with your settings
```

To build: `cargo build --release` (everything, Notes, Music and Remote too; `bootstrap.sh` does the same; `dusk install` then leaves Remote out if you don't want it). Needs `cairo`, `pango` and `pam` (plus `pkgconf`).
No clang/bindgen is needed: the PAM binding is hand-written in `crates/lock/src/pam.rs`.
