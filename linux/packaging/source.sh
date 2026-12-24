#!/bin/bash
# Makes the source that the packages are built from, with every Rust library in it, as
# the machines that build for a distribution have no network:
#   linux/packaging/source.sh OUT [server]
# That is of the client, or of the server. Prints the version. A tag such as linux-v0.1.0
# or server-v0.1.0 gives 0.1.0, anything else a version that counts as older than it.
set -euo pipefail
case "$#${2:-}" in
    1) name=filgruvan part=linux program=filer
       # The server too: the client's tests run a real one, and Cargo wants to see it.
       files=(LICENSE linux server) targets=() ;;
    2server) name=filgruvan-server part=server program=filgruvan
       # Its releases also have the program for Macs.
       files=(LICENSE server deploy/linux) targets=(aarch64-apple-darwin) ;;
    *) echo "Usage: $0 OUT [server]" >&2; exit 1 ;;
esac
mkdir -p "$1"
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/../.."
export TZ=UTC LC_ALL=C

version=$(sed -n '/^\[package\]/,/^\[lib\]/s/^version = "\(.*\)"/\1/p' $part/Cargo.toml)
tag=$(git describe --exact-match --tags --match "$part-v*" HEAD 2>/dev/null || true)
if [ -n "$tag" ]; then
    [ "$tag" = "$part-v$version" ] || { echo "The tag is $tag, but $part/Cargo.toml says $version." >&2; exit 1; }
else
    version="$version~git$(git show -s --format=%cd --date=format-local:%Y%m%d%H%M HEAD).$(git rev-parse --short=8 HEAD)"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
top=$work/$name-$version
mkdir "$top"
git ls-files -z -- "${files[@]}" | tar --null -T - -cf - | tar xf - -C "$top"
cargo vendor --locked --quiet --versioned-dirs --manifest-path "$top/$part/Cargo.toml" "$top/vendor" >/dev/null

# The licenses of what ends up in the program ask that their texts come with it.
notices=$top/THIRD-PARTY-LICENSES
echo "$program contains these Rust libraries. Their licenses follow." > "$notices"
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu "${targets[@]}"; do
    cargo tree --locked --manifest-path "$top/$part/Cargo.toml" --target $target -e normal --prefix none -f '{p}|{l}'
done | sed 's/ (proc-macro)//; s/ (\*)$//' | grep -v "^$program v" | sort -u | while IFS='|' read -r crate license; do
    folder=$top/vendor/${crate/ v/-}
    [ -d "$folder" ] || { echo "$folder isn't there" >&2; exit 1; }
    printf '\n\n======== %s: %s\n' "$crate" "$license"
    find "$folder" -maxdepth 1 -type f \( -iname 'licen[sc]e*' -o -iname 'copying*' -o -iname 'notice*' -o -iname 'unlicense*' \) | sort | while read -r file; do
        printf '\n---- %s\n\n' "$(basename "$file")"
        cat "$file"
    done
done >> "$notices"

when=$(git show -s --format=%ct HEAD)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$when" -C "$work" -cf - "$(basename "$top")" | xz -T0 -6 > "$out/$name-$version.tar.xz"
echo "$version"
