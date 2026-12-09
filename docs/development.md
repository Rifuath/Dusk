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
crates/notes   dusk-notes (vim editor, Markdown styling, Claude through the claude CLI)
crates/setup   dusk (Settings GUI + installer)
templates/     i3, kitty, zsh, picom, btop, xinitrc, greetd — rendered with your settings
```

To build: `cargo build --release`. Needs `cairo`, `pango` and `pam` (plus `pkgconf`).
No clang/bindgen is needed: the PAM binding is hand-written in `crates/lock/src/pam.rs`.
