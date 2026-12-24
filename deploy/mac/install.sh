#!/bin/bash
# Installs a built server on a Mac, or updates one:
#   make server && sudo deploy/mac/install.sh 192.168.1.20:/var/nfs/shared/filgruvan
# The argument is the NAS share, as UniFi Drive shows it for NFS. It never
# touches existing settings, keys or data.
#   make server && sudo deploy/mac/install.sh cache
# makes this Mac a cache for an office instead, see docs/office-cache.md.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ "$(id -u)" = 0 ] || { echo "Run this with sudo." >&2; exit 1; }
binary=server/target/release/filgruvan
[ -x "$binary" ] || { echo "Build the server first: make server" >&2; exit 1; }
daemons=/Library/LaunchDaemons
settings=/usr/local/etc/filgruvan
data=/usr/local/var/filgruvan

is_cache=
[ "${1:-}" != cache ] || { is_cache=yes; shift; }

if [ -z "$is_cache" ] && [ ! -e "$daemons/com.twarge.filgruvan.mount.plist" ] && [[ "${1:-}" != *:/* ]]; then
    echo "Name the NAS share, for example 192.168.1.20:/var/nfs/shared/filgruvan" >&2
    exit 1
fi

if ! dscl . -read /Users/_filgruvan >/dev/null 2>&1; then
    # A free number in the range macOS leaves for such accounts.
    number=400
    while dscl . -list /Users UniqueID | awk '{print $2}' | grep -qx "$number" ||
        dscl . -list /Groups PrimaryGroupID | awk '{print $2}' | grep -qx "$number"; do number=$((number + 1)); done
    dscl . -create /Groups/_filgruvan PrimaryGroupID "$number"
    dscl . -create /Users/_filgruvan UniqueID "$number"
    dscl . -create /Users/_filgruvan PrimaryGroupID "$number"
    dscl . -create /Users/_filgruvan RealName "Filgruvan server"
    dscl . -create /Users/_filgruvan UserShell /usr/bin/false
    dscl . -create /Users/_filgruvan NFSHomeDirectory /var/empty
    dscl . -create /Users/_filgruvan IsHidden 1
fi

install -d -m 0755 /usr/local/bin /usr/local/etc /usr/local/var /usr/local/var/log
install -d -o _filgruvan -g _filgruvan -m 0700 "$settings" "$settings/tls"
install -d -o _filgruvan -g _filgruvan -m 0700 "$data"
if [ -n "$is_cache" ]; then
    log=/usr/local/var/log/filgruvan-cache.log
    [ -e "$log" ] || install -o _filgruvan -g _filgruvan -m 0640 /dev/null "$log"
    if [ ! -e "$settings/cache.toml" ]; then
        sed -e "s|/var/cache/filgruvan|$data/cache|" server/cache.example.toml > "$settings/cache.toml"
        chown _filgruvan:_filgruvan "$settings/cache.toml"
        chmod 0600 "$settings/cache.toml"
    fi
    install -m 0755 "$binary" /usr/local/bin/filgruvan.new
    mv /usr/local/bin/filgruvan.new /usr/local/bin/filgruvan
    install -m 0644 deploy/mac/com.twarge.filgruvan.cache.plist "$daemons/"
    if launchctl print system/com.twarge.filgruvan.cache >/dev/null 2>&1; then
        launchctl kickstart -k system/com.twarge.filgruvan.cache
        echo "Updated and restarted."
    else
        echo "Installed. docs/office-cache.md goes on from here."
    fi
    exit
fi
[ -d "$data/nas" ] || install -d -o _filgruvan -g _filgruvan -m 0700 "$data/nas"
[ -e /usr/local/var/log/filgruvan.log ] || install -o _filgruvan -g _filgruvan -m 0640 /dev/null /usr/local/var/log/filgruvan.log
if [ ! -e "$settings/filgruvan.toml" ]; then
    sed -e "s|/var/lib/filgruvan|$data|; s|/mnt/filgruvan|$data/nas|; s|/etc/filgruvan/tls|$settings/tls|" \
        server/filgruvan.example.toml > "$settings/filgruvan.toml"
    chown _filgruvan:_filgruvan "$settings/filgruvan.toml"
    chmod 0600 "$settings/filgruvan.toml"
fi
install -m 0755 "$binary" /usr/local/bin/filgruvan.new
mv /usr/local/bin/filgruvan.new /usr/local/bin/filgruvan

if [ -n "${1:-}" ]; then
    install -m 0644 deploy/mac/com.twarge.filgruvan.mount.plist "$daemons/"
    plutil -replace ProgramArguments.3 -string "$1" "$daemons/com.twarge.filgruvan.mount.plist"
    launchctl bootout system/com.twarge.filgruvan.mount 2>/dev/null || true
    launchctl bootstrap system "$daemons/com.twarge.filgruvan.mount.plist"
fi
install -m 0644 deploy/mac/com.twarge.filgruvan.server.plist "$daemons/"
if launchctl print system/com.twarge.filgruvan.server >/dev/null 2>&1; then
    launchctl kickstart -k system/com.twarge.filgruvan.server
    echo "Updated and restarted."
else
    echo "Installed. docs/install.md, “Set up a server”, goes on from here."
fi
