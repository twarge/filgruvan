#!/bin/bash
# Builds the .rpm from what source.sh made, on Fedora:
#   linux/packaging/rpm.sh SOURCE.tar.xz OUT [--source]
# With --source, only the source package that Copr takes.
set -euo pipefail
source=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
what=-bb
[ "${3:-}" = --source ] && what=-bs
packaging=$(realpath "$(dirname "$0")")

version=$(basename "$source" .tar.xz)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/SOURCES"
cp "$source" "$work/SOURCES/"
day=$(LC_ALL=C TZ=UTC date -r "$source" "+%a %b %d %Y")
sed "s/@VERSION@/${version#filgruvan-}/; s/@DATE@/$day/" "$packaging/filgruvan.spec" > "$work/filgruvan.spec"
rpmbuild $what --define "_topdir $work" "$work/filgruvan.spec"
find "$work/RPMS" "$work/SRPMS" -name '*.rpm' ! -name '*-debug*' -exec mv {} "$out" \;
