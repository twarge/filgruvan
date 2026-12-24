#!/bin/sh
# Sets up a Filgruvan cache for an office on this machine, for whoever runs
# this: the program in ~/.local/bin, its settings in ~/.config/filgruvan. It
# starts now and at each login. "filgruvan cache --stop" ends that.
set -eu

link='@LINK@'
version='@VERSION@'

fail() {
    echo "$1" >&2
    exit 1
}

# All of it is read before any of it runs, in case the connection breaks.
main() {
    [ "$(id -u)" != 0 ] || fail 'Run this as yourself, without sudo.'
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) system=macos-aarch64 ;;
        Linux-x86_64) system=linux-x86_64 ;;
        Linux-aarch64) system=linux-aarch64 ;;
        *) fail 'A cache needs a Mac with Apple silicon, or Linux on x86-64 or ARM.' ;;
    esac
    command -v openssl >/dev/null || fail 'This needs openssl. Install it, then run this again.'

    program=$(command -v filgruvan || true)
    if [ -z "$program" ] || [ "$("$program" --version 2>/dev/null)" != "filgruvan $version" ]; then
        program=$HOME/.local/bin/filgruvan
        release=https://github.com/twarge/filgruvan/releases/download/server-v$version
        # The server has its own at hand, for the same kind of system.
        from=$link/program
        [ "$system" = '@SYSTEM@' ] || from=$release/filgruvan-$system
        echo "Getting the program…"
        mkdir -p "$HOME/.local/bin"
        # Beside the old one, which may be running.
        curl -fsSL "$from" -o "$program.new" || fail "That didn't work. Install filgruvan $version some other way, then run this again."
        if [ "$system" != '@SYSTEM@' ]; then
            wanted=$(curl -fsSL "$release/SHA256SUMS" | sed -n "s/ [ *]filgruvan-$system\$//p")
            got=$(openssl dgst -sha256 -r "$program.new" | cut -d ' ' -f 1)
            if [ -z "$wanted" ] || [ "$wanted" != "$got" ]; then
                rm -f "$program.new"
                fail "What came isn't what the release says it should be, so it was deleted."
            fi
        fi
        chmod 755 "$program.new"
        "$program.new" --version >/dev/null || fail "$program.new doesn't run on this system."
        mv "$program.new" "$program"
    fi

    "$program" cache --join "$link"
    "$program" cache --start
    echo
    echo "To stop it: $program cache --stop"
    echo "Its settings, such as how much of the disk it may use: ~/.config/filgruvan/cache.toml"
}

main
