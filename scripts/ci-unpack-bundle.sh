#!/bin/sh
# Unpack the unsigned Northstar.app that the CI build job uploaded.
#
# The build job runs every build script and dependency, so its archive is not
# trusted: before the signing job imports the key, refuse any entry outside
# Northstar.app/, any path with "." or ".." parts, and any symbolic link.
set -eu
ARCHIVE=${1:?Usage: ci-unpack-bundle.sh ARCHIVE DESTINATION}
DESTINATION=${2:?Usage: ci-unpack-bundle.sh ARCHIVE DESTINATION}
[ ! -e "$DESTINATION/Northstar.app" ] || { echo "$DESTINATION/Northstar.app already exists." >&2; exit 1; }
zipinfo -1 "$ARCHIVE" | while IFS= read -r ENTRY; do
    case "$ENTRY" in
        Northstar.app/*) ;;
        *) echo "Unexpected archive entry: $ENTRY" >&2; exit 1 ;;
    esac
    case "/${ENTRY%/}/" in
        */../*|*/./*|*//*) echo "Unsafe archive path: $ENTRY" >&2; exit 1 ;;
    esac
done
# zipinfo's long listing starts each entry with its file mode; "l" is a link.
if zipinfo "$ARCHIVE" | grep -q '^l'; then
    echo "The archive contains a symbolic link." >&2
    exit 1
fi
mkdir -p "$DESTINATION"
ditto -x -k "$ARCHIVE" "$DESTINATION"
if [ -n "$(find "$DESTINATION/Northstar.app" -type l)" ]; then
    echo "The unpacked bundle contains a symbolic link." >&2
    exit 1
fi
