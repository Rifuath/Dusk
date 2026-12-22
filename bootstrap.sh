#!/usr/bin/env bash
# Fresh Arch → dusk desktop. Run from the repo folder as your normal user:
#   ./bootstrap.sh            (asks before big changes)
#   ./bootstrap.sh --yes      (no questions)
# Any extra flags go to `dusk install` (see `dusk install --help`).
set -euo pipefail
cd "$(dirname "$0")"

echo "==> Build tools (rust, cairo, pango, libpulse)"
sudo pacman -S --needed base-devel git rust pkgconf cairo pango pam libpulse

echo "==> Building dusk (release)"
cargo build --release

exec ./target/release/dusk install "$@"
