#!/bin/bash
# Installs Filer for the person who runs this, or updates it. Not with sudo:
#   make linux && linux/install.sh
# It never touches files or accounts.
set -euo pipefail
cd "$(dirname "$0")"
[ "$(uname)" = Linux ] || { echo "This is for Linux." >&2; exit 1; }
[ "$(id -u)" != 0 ] || { echo "Run this without sudo: Filer belongs to one person." >&2; exit 1; }
binary=target/release/filer
[ -x "$binary" ] || { echo "Build it first: make linux" >&2; exit 1; }

bin=$HOME/.local/bin
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
apps=${XDG_DATA_HOME:-$HOME/.local/share}/applications
mkdir -p "$bin" "$units" "$apps"
# Through a new file, so that a running one keeps the old one until it restarts.
install -m 0755 "$binary" "$bin/filer.new"
mv "$bin/filer.new" "$bin/filer"
install -m 0644 filer.service "$units/filer.service"
# A browser doesn't know this folder by itself.
sed "s|^Exec=filer|Exec=\"$bin/filer\"|" filer.desktop > "$apps/filer.desktop"
if command -v xdg-mime >/dev/null; then xdg-mime default filer.desktop x-scheme-handler/filgruvan || true; fi
if systemctl --user daemon-reload 2>/dev/null; then
    if systemctl --user is-active --quiet filer; then systemctl --user restart filer; echo "Updated and restarted."; exit; fi
else
    echo "There is no systemd for you here. Start it by hand: filer run"
fi
case ":$PATH:" in
    *":$bin:"*) echo "Installed. Go on with: filer sign-in files.example.com" ;;
    *) echo "Installed. Go on with: $bin/filer sign-in files.example.com" ;;
esac
