#!/bin/sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"
CONFIGURATION=${1:-release}
case "$CONFIGURATION" in debug|release) ;; *) exit 2 ;; esac
# Any further arguments are extra Swift build flags, for example compile-time defines.
if [ "$#" -gt 0 ]; then shift; fi
# NORTHSTAR_VERSION names a release build; without it the build carries the
# development version from App/Info.plist. The app, CLI, service and transfer
# helper all report the same version.
NORTHSTAR_VERSION=${NORTHSTAR_VERSION:-$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' App/Info.plist)}
printf '%s\n' "$NORTHSTAR_VERSION" | grep -Eqx '[0-9]+(\.[0-9]+){1,2}(-dev)?' ||
    { echo "Invalid NORTHSTAR_VERSION: $NORTHSTAR_VERSION" >&2; exit 2; }
# CFBundleVersion takes only numbers and periods: a release uses its version,
# a development build keeps the bundle version from App/Info.plist.
case "$NORTHSTAR_VERSION" in
    *-dev) BUNDLE_VERSION=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' App/Info.plist) ;;
    *) BUNDLE_VERSION=$NORTHSTAR_VERSION ;;
esac
export NORTHSTAR_VERSION
if [ -n "${NORTHSTAR_RELEASE_REPOSITORY:-}" ]; then
    printf '%s\n' "$NORTHSTAR_RELEASE_REPOSITORY" | grep -Eqx '[A-Za-z0-9-]+/[A-Za-z0-9._-]+' ||
        { echo "Invalid NORTHSTAR_RELEASE_REPOSITORY: $NORTHSTAR_RELEASE_REPOSITORY" >&2; exit 2; }
fi
# The command-line tool has no bundle, so its version is an Info.plist embedded
# in the executable. Package.swift links the file NORTHSTAR_CLI_INFO_PLIST names;
# a path per version makes SwiftPM relink when the version changes.
CLI_INFO_DIR="$ROOT/.build/version/$NORTHSTAR_VERSION"
NORTHSTAR_CLI_INFO_PLIST="$CLI_INFO_DIR/northstar-cli-Info.plist"
mkdir -p "$CLI_INFO_DIR"
rm -f "$NORTHSTAR_CLI_INFO_PLIST"
/usr/libexec/PlistBuddy -c 'Add :CFBundleIdentifier string dev.northstar.cli' \
    -c 'Add :CFBundleName string northstar' \
    -c 'Add :CFBundleInfoDictionaryVersion string 6.0' \
    -c "Add :CFBundleShortVersionString string $NORTHSTAR_VERSION" \
    -c "Add :CFBundleVersion string $BUNDLE_VERSION" "$NORTHSTAR_CLI_INFO_PLIST" >/dev/null
export NORTHSTAR_CLI_INFO_PLIST
sh scripts/build-daemon.sh "$CONFIGURATION"
sh scripts/build-transfer.sh "$CONFIGURATION"
sh scripts/build-openvpn.sh
SDK_PATH=$(xcrun --sdk macosx --show-sdk-path)
SDK_VERSION=$(xcrun --sdk macosx --show-sdk-version)
MINIMUM_OS=$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' App/Info.plist)
# SwiftPM's Xcode build backend can stamp the deployment target as the linked
# SDK version. AppKit then selects its pre-Liquid Glass compatibility design.
# Preserve the minimum OS, but explicitly link against the SDK used to compile.
swift build -c "$CONFIGURATION" --disable-sandbox --sdk "$SDK_PATH" --cache-path .build/cache \
    -Xswiftc -module-cache-path -Xswiftc .build/module-cache \
    -Xlinker -platform_version -Xlinker macos -Xlinker "$MINIMUM_OS" -Xlinker "$SDK_VERSION" "$@"
BIN=$(swift build -c "$CONFIGURATION" --show-bin-path --disable-sandbox --cache-path .build/cache)
python3 scripts/verify-gui-sdk.py "$BIN/Northstar" "$SDK_VERSION" "$MINIMUM_OS"
RUST_PROFILE=$CONFIGURATION
swift -module-cache-path .build/module-cache scripts/make-icon.swift .build/Northstar.iconset
iconutil -c icns .build/Northstar.iconset -o .build/Northstar.icns
APP="$ROOT/.build/package/Northstar.app"
# Publish only a fully signed and verified bundle. A failed build leaves the
# previously packaged application intact.
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Library/LaunchAgents"
cp App/Info.plist "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $NORTHSTAR_VERSION" \
    -c "Set :CFBundleVersion $BUNDLE_VERSION" "$APP/Contents/Info.plist"
# The GitHub repository this build updates itself from, as OWNER/NAME. Builds
# without one do not look for updates.
if [ -n "${NORTHSTAR_RELEASE_REPOSITORY:-}" ]; then
    /usr/libexec/PlistBuddy -c "Add :NorthstarReleaseRepository string $NORTHSTAR_RELEASE_REPOSITORY" "$APP/Contents/Info.plist"
fi
cp App/dev.northstar.login.plist "$APP/Contents/Library/LaunchAgents/"
cp "$BIN/NorthstarLogin" "$APP/Contents/MacOS/NorthstarLogin"
cp "$BIN/Northstar" "$APP/Contents/MacOS/Northstar"
cp "$BIN/northstar-cli" "$APP/Contents/Resources/northstar"
cp ".build/rust/$RUST_PROFILE/northstard" "$APP/Contents/Resources/northstard"
cp ".build/transfer/$CONFIGURATION/northstar-transfer" "$APP/Contents/Resources/northstar-transfer"
cp .build/openvpn/bin/openvpn "$APP/Contents/Resources/openvpn"
mkdir -p "$APP/Contents/Resources/Licenses"
cp .build/openvpn/licenses/* .build/openvpn/SOURCES "$APP/Contents/Resources/Licenses/"
for COMPONENT in telio-firewall telio-network-monitors telio-core telio-wg telio-traversal neptun; do
    mkdir -p "$APP/Contents/Resources/Licenses/$COMPONENT"
    cp "Vendor/$COMPONENT/LICENSE" "Vendor/$COMPONENT/UPSTREAM.json" "Vendor/$COMPONENT/README.md" \
        "$APP/Contents/Resources/Licenses/$COMPONENT/"
done
mkdir -p "$APP/Contents/Resources/Licenses/northstar-transport"
cp Vendor/northstar-transport/LICENSE Vendor/northstar-transport/README.md \
    "$APP/Contents/Resources/Licenses/northstar-transport/"
ditto "$BIN/Northstar_NorthstarApp.bundle" "$APP/Contents/Resources/Northstar_NorthstarApp.bundle"
cp scripts/install-service.sh scripts/install-update.sh scripts/signing-certificate.sha1 scripts/uninstall-service.sh scripts/install-pf.sh scripts/recover-pf.sh LICENSE NOTICE "$APP/Contents/Resources/"
if [ -f .build/Northstar.icns ]; then cp .build/Northstar.icns "$APP/Contents/Resources/Northstar.icns"; fi
chmod 755 "$APP/Contents/MacOS/Northstar" "$APP/Contents/Resources/northstar" "$APP/Contents/Resources/northstard"
# Signed with NORTHSTAR_SIGN_IDENTITY when it is set, otherwise ad-hoc.
sh scripts/sign-app.sh "$APP"
mkdir -p "$ROOT/dist"
rm -rf "$ROOT/dist/Northstar.app"
mv "$APP" "$ROOT/dist/Northstar.app"
echo "Built $ROOT/dist/Northstar.app"
