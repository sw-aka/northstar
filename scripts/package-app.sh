#!/bin/sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"
CONFIGURATION=${1:-release}
case "$CONFIGURATION" in debug|release) ;; *) exit 2 ;; esac
# Any further arguments are extra Swift build flags, for example compile-time defines.
if [ "$#" -gt 0 ]; then shift; fi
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
cp scripts/install-service.sh scripts/uninstall-service.sh scripts/install-pf.sh scripts/recover-pf.sh LICENSE NOTICE "$APP/Contents/Resources/"
if [ -f .build/Northstar.icns ]; then cp .build/Northstar.icns "$APP/Contents/Resources/Northstar.icns"; fi
chmod 755 "$APP/Contents/MacOS/Northstar" "$APP/Contents/Resources/northstar" "$APP/Contents/Resources/northstard"
for BINARY in "$APP/Contents/MacOS/NorthstarLogin" "$APP/Contents/Resources/northstar" "$APP/Contents/Resources/northstard"; do codesign --force --sign - --timestamp=none "$BINARY"; done
codesign --force --sign - --options runtime,library,hard,kill --timestamp=none "$APP/Contents/Resources/northstar-transfer"
codesign --force --sign - --options runtime,library,hard,kill --timestamp=none "$APP/Contents/Resources/openvpn"
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"
mkdir -p "$ROOT/dist"
rm -rf "$ROOT/dist/Northstar.app"
mv "$APP" "$ROOT/dist/Northstar.app"
echo "Built $ROOT/dist/Northstar.app"
