#!/bin/sh
# Sign a packaged Northstar.app and every program inside it.
#
# NORTHSTAR_SIGN_IDENTITY is a code-signing identity (its SHA-1 hash or name),
# optionally in the keychain NORTHSTAR_SIGN_KEYCHAIN. Without it, ad-hoc signing.
set -eu
APP=${1:?Usage: sign-app.sh path/to/Northstar.app}
SIGN_IDENTITY=${NORTHSTAR_SIGN_IDENTITY:--}
sign() {
    if [ -n "${NORTHSTAR_SIGN_KEYCHAIN:-}" ]; then
        codesign --force --sign "$SIGN_IDENTITY" --keychain "$NORTHSTAR_SIGN_KEYCHAIN" --timestamp=none "$@"
    else
        codesign --force --sign "$SIGN_IDENTITY" --timestamp=none "$@"
    fi
}
for BINARY in "$APP/Contents/MacOS/NorthstarLogin" "$APP/Contents/Resources/northstar" "$APP/Contents/Resources/northstard"; do sign "$BINARY"; done
sign --options runtime,library,hard,kill "$APP/Contents/Resources/northstar-transfer"
sign --options runtime,library,hard,kill "$APP/Contents/Resources/openvpn"
sign "$APP"
codesign --verify --deep --strict "$APP"
