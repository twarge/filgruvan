#!/bin/bash
# Builds the .deb from what source.sh made, on Debian or Ubuntu:
#   linux/packaging/deb.sh SOURCE.tar.xz OUT [--source]
# With --source, only the source package that Launchpad takes, not signed yet. The
# source's name says whether that is the client or the server.
set -euo pipefail
source=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
only=${3:-}
debian=$(realpath "$(dirname "$0")")/debian
. /etc/os-release

version=$(basename "$source" .tar.xz)
name=filgruvan part=linux
case "$version" in filgruvan-server-*)
    name=filgruvan-server part=server
    debian=$(realpath "$(dirname "$0")/../../deploy/linux/debian") ;;
esac
version=${version#"$name-"}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$source" "$work/${name}_$version.orig.tar.xz"
tar xf "$source" -C "$work"
cd "$work/$name-$version"
cp -r "$debian" .
cat > debian/changelog <<END
$name ($version-1~$ID$VERSION_ID.1) ${VERSION_CODENAME}; urgency=medium

  * See https://github.com/twarge/filgruvan/commits/main/$part

 -- Filgruvan <twarge@users.noreply.github.com>  $(date -R -r "$source")
END
if [ "$only" = --source ]; then
    dpkg-buildpackage -S -d -us -uc
    mv ../*.dsc ../*.debian.tar.* ../*.orig.tar.* ../*_source.changes ../*_source.buildinfo "$out"
else
    dpkg-buildpackage -b -us -uc
    mv ../*.deb "$out"
fi
