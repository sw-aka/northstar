#!/bin/sh
# Choose or check a build number on a GitHub Actions runner; prints it.
#
#   ci-version.sh test               the next test build number
#   ci-version.sh release VERSION    VERSION, if it is a new, higher release
#
# Reads every tag and every release, drafts included (seeing drafts needs a
# token with contents: write), and refuses unless GITHUB_SHA is newer than the
# commit of the last build or release, so numbers follow the history of main.
set -eu
: "${GITHUB_REPOSITORY:?Run this on a GitHub Actions runner}" "${GITHUB_SHA:?Run this on a GitHub Actions runner}"
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
CHANNEL=${1:?Usage: ci-version.sh test | ci-version.sh release VERSION}
case "$CHANNEL" in test|release) ;; *) echo "Usage: ci-version.sh test | ci-version.sh release VERSION" >&2; exit 2 ;; esac
TAGS=$(mktemp)
NAMES=$(mktemp)
trap 'rm -f "$TAGS" "$NAMES"' EXIT
gh api "repos/$GITHUB_REPOSITORY/tags" --paginate --jq '.[].name' > "$TAGS"
# A draft release has a tag name but no tag yet: it takes a number, but there is
# no commit to compare with.
{ cat "$TAGS"; gh api "repos/$GITHUB_REPOSITORY/releases" --paginate --jq '.[].tag_name'; } > "$NAMES"
LATEST=$(python3 "$ROOT/scripts/release-version.py" latest "$CHANNEL" < "$TAGS")
if [ -n "$LATEST" ]; then
    # "ahead" means GITHUB_SHA comes after the earlier build on the same line.
    STATUS=$(gh api "repos/$GITHUB_REPOSITORY/compare/$LATEST...$GITHUB_SHA" --jq .status)
    if [ "$STATUS" != ahead ]; then
        echo "::error::$GITHUB_SHA is not newer than $LATEST (compare: $STATUS). If $LATEST is not on main, for example after a force push, delete that tag and its release." >&2
        exit 1
    fi
fi
if [ "$CHANNEL" = test ]; then
    python3 "$ROOT/scripts/release-version.py" test < "$NAMES"
else
    python3 "$ROOT/scripts/release-version.py" release "${2:?Usage: ci-version.sh release VERSION}" < "$NAMES"
fi
