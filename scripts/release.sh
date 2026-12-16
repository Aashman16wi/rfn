#!/usr/bin/env bash
# Prepare a release of rfn.
#
# The steps that are done here:
#   1. the working tree has to be clean, so nothing is lost
#   2. Cargo.toml says the version that is released
#   3. the changelog has to know that version
#   4. the checks have to be green (fmt, clippy, tests)
#   5. the tag v<version> is made, and pushed only with --push
#
# After the tag is pushed, the release workflow builds the programs for
# Linux and macOS and puts them on the release page.
#
# Usage: scripts/release.sh [--push] [--dry-run] [--skip-tests]

set -euo pipefail

PUSH=0
DRY_RUN=0
SKIP_TESTS=0

for argument in "$@"; do
  case "$argument" in
    --push) PUSH=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --skip-tests) SKIP_TESTS=1 ;;
    -h|--help)
      sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $argument" >&2
      exit 2
      ;;
  esac
done

cd "$(dirname "$0")/.."

# The version is written down in one place only: Cargo.toml.
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ -z "$VERSION" ]; then
  echo "The version could not be read from Cargo.toml" >&2
  exit 1
fi
TAG="v$VERSION"

echo "The version is $VERSION (the tag is $TAG)"

# A dirty tree means something is not committed yet. A tag only says what
# was committed, so everything that is missing would stay out of the
# release without anyone noticing.
if [ -n "$(git status --porcelain)" ]; then
  echo "The working tree has changes that are not committed:" >&2
  git status --short >&2
  echo "Commit them first, or use --dry-run to look at the rest." >&2
  exit 1
fi

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "The tag $TAG is already there." >&2
  exit 1
fi

if ! grep -q "^## $VERSION" CHANGELOG.md; then
  echo "CHANGELOG.md has no section for $VERSION." >&2
  echo "Write what changed in this version, then try again." >&2
  exit 1
fi

if [ "$SKIP_TESTS" -eq 0 ]; then
  echo "The checks are run..."
  cargo fmt --all -- --check
  cargo clippy -- -D warnings
  cargo test
else
  echo "The checks are skipped (--skip-tests)."
fi

if [ "$DRY_RUN" -eq 1 ]; then
  echo ""
  echo "This was a dry run. Nothing was tagged and nothing was pushed."
  echo "For the real thing: scripts/release.sh --push"
  exit 0
fi

git tag -a "$TAG" -m "rfn $VERSION"
echo "The tag $TAG is made."

if [ "$PUSH" -eq 1 ]; then
  git push origin "$TAG"
  echo "The tag is pushed. The release workflow is now building the programs."
  echo "Watch it with: gh run watch"
else
  echo ""
  echo "The tag is made but not pushed. To push it: git push origin $TAG"
fi
