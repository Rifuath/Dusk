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
   PipeWire, NetworkManager, greetd, and others. It asks once if you want [Remote](popups.md#remote-your-other-pcs)
   (your other PCs' screens); yes adds Tailscale, no leaves out Remote and its key.
3. Copies the binaries to `/usr/local/bin`.
4. Writes `~/.config/i3/config`, `~/.config/kitty/kitty.conf`, Dusk's zsh setup
   (`~/.config/dusk/zsh/dusk.zsh`), a btop theme, `~/.xinitrc` and `~/.config/dusk/config.toml`.
   Any existing file is backed up as `*.bak-<time>`. `~/.zshrc` is made once and then left to
   you (one line in it loads Dusk's part).
5. Enables NetworkManager, plus Bluetooth, TLP (laptops only), vboxservice (VirtualBox only) and
   Tailscale (with Remote only; you sign in yourself with `sudo tailscale up`).
6. On laptops with NVIDIA (Turing or newer), lets the GPU power off fully when idle (RTD3).
7. Swaps your login manager for `dusk-greet`. It asks before doing this.
8. Not by default: `--grub` also gives the boot menu (GRUB) a Catppuccin Mocha look, laid
   out like Catppuccin's GRUB theme: a plain dark background (#0d0f12, Dusk's own), the Arch logo in blue,
   the entries under it (an icon each) and "Booting in 5 seconds", in
   GRUB's own Unifont. Only on machines that boot with GRUB (on EFI it asks the firmware
   which loader started). `dusk grub off` brings back the menu you had
   (`/etc/default/grub.bak-dusk`). It also tidies the list: GRUB's "(EFI BootNext)" entries
   (one per firmware boot entry, GRUB itself included) are turned off
   (`GRUB_DISABLE_BOOTNEXT=true`), and Windows, when the firmware has it, gets one plain
   "Windows" entry (`/etc/grub.d/35_dusk_windows`). GRUB's keys are fixed: ↑ ↓ (also Ctrl+P / Ctrl+N),
   Home / End, Enter, `e` edit, `c` console; it has no setting for `j` / `k`.

Useful flags:

```sh
dusk install --dry-run                    # show what would happen
dusk install --wallpaper ~/Pictures/night.gif
dusk install --mod super                  # default: Alt in a VM, Super otherwise
dusk install --darken 0.4                 # even darker backgrounds
dusk install --no-greeter                 # keep LightDM/SDDM
./bootstrap.sh --remote no                # without Remote and Tailscale (yes: with them); remembered
dusk install --grub                       # also the boot menu's look (not boot-tested yet)
dusk grub on                              # the boot menu's look; `dusk grub off` undoes it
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
