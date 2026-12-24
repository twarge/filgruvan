#!/bin/bash
# Installs a built server on Ubuntu, or updates one:
#   make server && sudo deploy/linux/install.sh
# It never touches existing settings, keys or data.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ "$(id -u)" = 0 ] || { echo "Run this with sudo." >&2; exit 1; }
! dpkg -s filgruvan-server >/dev/null 2>&1 || { echo "The filgruvan-server package is installed. Update that instead." >&2; exit 1; }
binary=server/target/release/filgruvan
[ -x "$binary" ] || { echo "Build the server first: make server" >&2; exit 1; }

id filgruvan >/dev/null 2>&1 || useradd --system --home-dir /var/lib/filgruvan --shell /usr/sbin/nologin filgruvan
# The service itself sees this folder read-only.
install -d -o filgruvan -g filgruvan -m 0700 /etc/filgruvan /etc/filgruvan/tls
install -d -o filgruvan -g filgruvan -m 0700 /var/lib/filgruvan
[ -e /etc/filgruvan/filgruvan.toml ] ||
    install -o filgruvan -g filgruvan -m 0600 server/filgruvan.example.toml /etc/filgruvan/filgruvan.toml
# Through a new file, so that a running server keeps the old one until it restarts.
install -m 0755 "$binary" /usr/local/bin/filgruvan.new
mv /usr/local/bin/filgruvan.new /usr/local/bin/filgruvan
install -m 0644 deploy/linux/filgruvan.service deploy/linux/filgruvan-cache.service /etc/systemd/system/
install -d -m 0755 /usr/local/lib/filgruvan-reader
install -m 0644 deploy/linux/filgruvan-reader.socket deploy/linux/filgruvan-reader@.service /etc/systemd/system/
systemctl daemon-reload
systemctl try-restart filgruvan-cache
systemctl enable --quiet filgruvan-reader.socket
systemctl restart filgruvan-reader.socket
command -v pdftotext >/dev/null || echo "PDFs can't be searched by contents without: sudo apt install poppler-utils"
if systemctl is-active --quiet filgruvan; then systemctl restart filgruvan; echo "Updated and restarted."; exit; fi

if [ "$(cat /proc/sys/crypto/fips_enabled 2>/dev/null)" != 1 ]; then
    echo "This system isn't in FIPS mode. On Ubuntu Pro: sudo pro enable fips-updates, then restart it."
fi
echo "Installed. docs/install.md, “Set up a server”, goes on from here."
