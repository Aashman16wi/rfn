#!/usr/bin/env bash
# Put a new version of rfn into the AUR package.
#
# The AUR package takes its source from crates.io, so a new version is a
# new version on crates.io. This script takes the version that is on
# crates.io, writes it into the PKGBUILD, writes the checksum of the file
# next to it, and makes the .SRCINFO file that the AUR reads.
#
# Usage: scripts/aur-update.sh <version> [aur-directory]
#
# The default AUR directory is ~/aur/rfn.

set -euo pipefail

VERSION="${1:-}"
AUR_DIR="${2:-$HOME/aur/rfn}"

if [ -z "$VERSION" ]; then
  echo "Which version? Try: scripts/aur-update.sh 0.2.0" >&2
  exit 1
fi

if [ ! -f "$AUR_DIR/PKGBUILD" ]; then
  echo "There is no PKGBUILD in $AUR_DIR" >&2
  exit 1
fi

# The checksum of the file on crates.io. crates.io answers with a small piece
# of text that has the checksum in it. The answer has to be asked for with
# a name, so that crates.io knows who is asking.
echo "Looking for rfn $VERSION on crates.io..."
ANSWER=$(curl -sSf \
  -A "rfn-aur-update (local script)" \
  "https://crates.io/api/v1/crates/rfn/$VERSION")

CHECKSUM=$(printf '%s' "$ANSWER" | python3 -c '
import json, sys
data = json.load(sys.stdin)
print(data["version"]["checksum"])
')

if [ -z "$CHECKSUM" ]; then
  echo "crates.io did not give a checksum for rfn $VERSION" >&2
  exit 1
fi

echo "the checksum is $CHECKSUM"

# The version in the PKGBUILD, and the checksum under it.
sed -i "s/^pkgver=.*/pkgver=$VERSION/" "$AUR_DIR/PKGBUILD"
sed -i "s/^sha256sums=.*/sha256sums=('$CHECKSUM')/" "$AUR_DIR/PKGBUILD"

# A new version is a new release of the package, so the release number
# starts at one again.
sed -i "s/^pkgrel=.*/pkgrel=1/" "$AUR_DIR/PKGBUILD"

# The .SRCINFO file is what the AUR shows. It is made from the PKGBUILD, so
# it is never written by hand.
(cd "$AUR_DIR" && makepkg --printsrcinfo > .SRCINFO)

echo ""
echo "The package is ready:"
(cd "$AUR_DIR" && git --no-pager diff --stat)
echo ""
echo "Look at it, then push it:"
echo "  cd $AUR_DIR && git add PKGBUILD .SRCINFO && git commit -m 'rfn $VERSION' && git push"
