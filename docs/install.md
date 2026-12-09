# Install

[← The Dusk manual](README.md)

## Install (fresh Arch)

```sh
git clone https://github.com/Rifuath/Dusk.git && cd Dusk
./bootstrap.sh
```

`bootstrap.sh` installs Rust, builds in release mode and runs `dusk install`. That:

1. Detects the machine: VM or not, NVIDIA GPU, battery, Bluetooth, current login manager.
2. Installs packages with `pacman --needed`: i3, kitty, the JetBrainsMono Nerd Font,
   PipeWire, NetworkManager, greetd, and others.
3. Copies the binaries to `/usr/local/bin`.
4. Writes `~/.config/i3/config`, `~/.config/kitty/kitty.conf`, Dusk's zsh setup
   (`~/.config/dusk/zsh/dusk.zsh`), a btop theme, `~/.xinitrc` and `~/.config/dusk/config.toml`.
   Any existing file is backed up as `*.bak-<time>`. `~/.zshrc` is made once and then left to
   you (one line in it loads Dusk's part).
5. Enables NetworkManager, plus Bluetooth, TLP (laptops only) and vboxservice (VirtualBox only).
6. On laptops with NVIDIA (Turing or newer), lets the GPU power off fully when idle (RTD3).
7. Swaps your login manager for `dusk-greet`. It asks before doing this.
8. On machines that boot with **GRUB**, gives the boot menu Dusk's look in Catppuccin Mocha:
   your wallpaper soft and dark behind a panel with the entries (an icon each: Arch, Windows,
   other Linux, firmware settings), the countdown and the keys. It's drawn on your machine
   (no downloads) into `/boot/grub/themes/dusk`; `/etc/default/grub` gets `GRUB_THEME` (the
   old one is kept as `/etc/default/grub.bak-dusk`), then `grub-mkconfig` runs. Machines
   with another boot loader (systemd-boot, rEFInd…) are left alone: on EFI it asks the
   firmware which loader started.

Useful flags:

```sh
dusk install --dry-run                    # show what would happen
dusk install --wallpaper ~/Pictures/night.gif
dusk install --mod super                  # default: Alt in a VM, Super otherwise
dusk install --darken 0.4                 # even darker backgrounds
dusk install --no-greeter                 # keep LightDM/SDDM
dusk install --no-grub                    # leave the boot menu as it is
dusk grub                                 # (re)make the boot menu's look, e.g. after a new wallpaper
dusk configs                              # only rewrite the user configs
dusk doctor                               # what's detected / missing
dusk gpu off                              # NVIDIA card off for good (Intel only); `dusk gpu on` undoes it
dusk palette                              # print the colours
```

## In a VirtualBox VM

- The setup detects VirtualBox and adds guest utils plus `VBoxClient-all` (clipboard, auto-resize).
- `mod` defaults to Alt because Windows grabs the Super key.
- kitty needs OpenGL. Without 3D acceleration it uses Mesa's software renderer, which works
  but costs some CPU. Use `--terminal xterm` if you'd rather avoid that.
