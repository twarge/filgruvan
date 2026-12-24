#!/bin/bash
# Builds the .deb from what source.sh made, on Debian or Ubuntu:
#   linux/packaging/deb.sh SOURCE.tar.xz OUT [--source]
# With --source, only the source package that Launchpad takes, not signed yet.
set -euo pipefail
source=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
only=${3:-}
packaging=$(realpath "$(dirname "$0")")
. /etc/os-release

version=$(basename "$source" .tar.xz)
version=${version#filgruvan-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$source" "$work/filgruvan_$version.orig.tar.xz"
tar xf "$source" -C "$work"
cd "$work/filgruvan-$version"
cp -r "$packaging/debian" .
cat > debian/changelog <<END
filgruvan ($version-1~$ID$VERSION_ID.1) ${VERSION_CODENAME}; urgency=medium

  * See https://github.com/twarge/filgruvan/commits/main/linux

 -- Filgruvan <twarge@users.noreply.github.com>  $(date -R -r "$source")
END
if [ "$only" = --source ]; then
    dpkg-buildpackage -S -d -us -uc
    mv ../*.dsc ../*.debian.tar.* ../*.orig.tar.* ../*_source.changes ../*_source.buildinfo "$out"
else
    dpkg-buildpackage -b -us -uc
    mv ../*.deb "$out"
fi
