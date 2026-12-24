#!/bin/sh
# Replace /Applications/Northstar.app with a downloaded release and update the
# background service. The app runs this as administrator from its own Resources
# folder: install-update.sh DOWNLOADED_APP VERSION OWNER_UID
#
# The download sits in a folder the user can write to, so nothing about it is
# trusted until a copy only root can change has passed every check here.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
fail() { echo "$1" >&2; exit 1; }
[ "$(id -u)" -eq 0 ] || fail 'Run with administrator privileges.'
[ "$#" -eq 3 ] || fail 'Usage: install-update.sh DOWNLOADED_APP VERSION OWNER_UID'
SOURCE=$1
VERSION=$2
OWNER_UID=$3
case "$OWNER_UID" in ''|*[!0-9]*|0) fail 'Pass the non-root client account UID.' ;; esac
RESOURCES=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APP=/Applications/Northstar.app
[ -d "$APP" ] && [ ! -L "$APP" ] || fail 'Northstar is not installed in the Applications folder.'
CERTIFICATE=$(cat "$RESOURCES/signing-certificate.sha1")
case "$CERTIFICATE" in *[!0-9a-f]*) fail 'The signing certificate record is damaged.' ;; esac
[ "${#CERTIFICATE}" -eq 40 ] || fail 'The signing certificate record is damaged.'
version_of() { /usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$1/Contents/Info.plist"; }

# Not in /Applications: administrators can rename entries there, and so could
# replace a checked copy. Only root can change this folder's parent. It is on
# the same volume as the app, so the moves below are plain renames.
WORK=$(mktemp -d '/Library/Application Support/NorthstarUpdate.XXXXXX')
CHANGING=
finish() {
    STATUS=$?
    trap - EXIT
    trap '' HUP INT TERM
    # Put the previous app and its service back unless everything succeeded.
    if [ -n "$CHANGING" ]; then
        if [ -d "$WORK/previous.app" ]; then
            [ ! -e "$APP" ] || mv "$APP" "$WORK/failed.app"
            mv "$WORK/previous.app" "$APP"
        fi
        /bin/sh "$APP/Contents/Resources/install-service.sh" "$OWNER_UID" >/dev/null 2>&1 ||
            launchctl print system/dev.northstar.daemon 2>/dev/null | grep -q 'state = running' ||
            echo 'The previous background service could not be restored. Choose Settings > General > Reinstall Service.' >&2
    fi
    # Leftovers must not turn a completed update into a failure.
    rm -rf "$WORK" 2>/dev/null || true
    exit "$STATUS"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM

NEW="$WORK/Northstar.app"
ditto --noqtn --noacl "$SOURCE" "$NEW" 2>/dev/null || fail 'The downloaded app could not be read. Try again.'
chown -RhP root:wheel "$NEW"
# The signature covers neither access lists nor modes, so set them here.
# chmod -RN would follow links out of the copy.
find -P "$NEW" ! -type l -exec chmod -N {} +
chmod -RP go-w,ug-s "$NEW"
codesign --verify --deep --strict \
    -R="identifier \"dev.northstar.client\" and certificate leaf = H\"$CERTIFICATE\"" "$NEW" 2>/dev/null ||
    fail 'The downloaded app is not signed by the Northstar project. It was not installed.'
[ "$(version_of "$NEW")" = "$VERSION" ] || fail "The downloaded app is not version $VERSION. It was not installed."
CURRENT=$(version_of "$APP")
[ "$CURRENT" != "$VERSION" ] && [ "$(printf '%s\n%s\n' "$CURRENT" "$VERSION" | sort -V | tail -1)" = "$VERSION" ] ||
    fail "Northstar $CURRENT is already installed. An update must be newer."

# The service comes from the checked copy, before that copy moves to where
# others could change it. Its output includes routine firewall messages.
CHANGING=1
OUTPUT=$(/bin/sh "$NEW/Contents/Resources/install-service.sh" "$OWNER_UID" 2>&1) ||
    fail "The background service could not be updated, so Northstar $CURRENT was kept. $(printf '%s\n' "$OUTPUT" | tail -1)"
mv "$APP" "$WORK/previous.app"
mv "$NEW" "$APP"
CHANGING=
echo "Northstar $VERSION installed."
