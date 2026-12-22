#!/bin/sh
# Build pinned OpenVPN with static OpenSSL inside the project; no host install.
# Downloads and builds only what is missing or out of date, so a cache of
# bin/, licenses/, openssl/ and the two version files skips all of it.
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BUILD="$ROOT/.build/openvpn"
OPENVPN_VERSION=2.7.8
OPENVPN_SHA256=c070d1d2440b5a6fca6c2c68645c98cd492116ac36ef4f0946177115532c8e36
OPENSSL_VERSION=3.5.9
OPENSSL_SHA256=603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a
case "$(uname -s):$(uname -m)" in Darwin:arm64) ;; *) echo 'This build targets macOS arm64' >&2; exit 1 ;; esac
mkdir -p "$BUILD/downloads" "$BUILD/bin" "$BUILD/licenses"
fetch() {
    file="$BUILD/downloads/$1"
    if [ ! -f "$file" ]; then curl --fail --location --proto '=https' --tlsv1.2 --retry 2 --max-time 180 "$2" -o "$file"; fi
    printf '%s  %s\n' "$3" "$file" | shasum -a 256 -c -
}
export MACOSX_DEPLOYMENT_TARGET=13.0
JOBS=${NORTHSTAR_BUILD_JOBS:-4}
if [ ! -f "$BUILD/openssl/lib/libssl.a" ] || [ "$(cat "$BUILD/openssl-version" 2>/dev/null || true)" != "$OPENSSL_VERSION" ]; then
    fetch "openssl-$OPENSSL_VERSION.tar.gz" "https://github.com/openssl/openssl/releases/download/openssl-$OPENSSL_VERSION/openssl-$OPENSSL_VERSION.tar.gz" "$OPENSSL_SHA256"
    tar -xzf "$BUILD/downloads/openssl-$OPENSSL_VERSION.tar.gz" -C "$BUILD"
    (cd "$BUILD/openssl-$OPENSSL_VERSION"
     ./Configure darwin64-arm64-cc no-shared no-tests no-module --prefix="$BUILD/openssl" --libdir=lib > "$BUILD/openssl-configure.log" 2>&1
     make -j"$JOBS" > "$BUILD/openssl-build.log" 2>&1
     make install_sw > "$BUILD/openssl-install.log" 2>&1)
    cp "$BUILD/openssl-$OPENSSL_VERSION/LICENSE.txt" "$BUILD/licenses/OpenSSL-Apache-2.0"
    printf '%s\n' "$OPENSSL_VERSION" > "$BUILD/openssl-version"
fi
BUILD_ID="$OPENVPN_VERSION-$OPENSSL_VERSION-restricted-v1"
if [ ! -f "$BUILD/bin/openvpn" ] || [ "$(cat "$BUILD/openvpn-version" 2>/dev/null || true)" != "$BUILD_ID" ]; then
    fetch "openvpn-$OPENVPN_VERSION.tar.gz" "https://swupdate.openvpn.org/community/releases/openvpn-$OPENVPN_VERSION.tar.gz" "$OPENVPN_SHA256"
    tar -xzf "$BUILD/downloads/openvpn-$OPENVPN_VERSION.tar.gz" -C "$BUILD"
    (cd "$BUILD/openvpn-$OPENVPN_VERSION"
     GIT=/usr/bin/false OPENSSL_CFLAGS="-I$BUILD/openssl/include" OPENSSL_LIBS="$BUILD/openssl/lib/libssl.a $BUILD/openssl/lib/libcrypto.a" \
     ./configure --prefix="$BUILD/output" --disable-lzo --disable-lz4 --enable-comp-stub \
       --disable-plugins --disable-plugin-auth-pam --disable-plugin-down-root --disable-dco \
       --disable-dns-updown-by-default --disable-unit-tests --disable-debug --disable-shared \
       --disable-dependency-tracking --disable-ntlm CFLAGS='-Os -fstack-protector-strong' \
       > "$BUILD/openvpn-configure.log" 2>&1
     make clean > "$BUILD/openvpn-clean.log" 2>&1
     make -j"$JOBS" > "$BUILD/openvpn-build.log" 2>&1)
    cp "$BUILD/openvpn-$OPENVPN_VERSION/src/openvpn/openvpn" "$BUILD/bin/openvpn"
    /usr/bin/strip -x "$BUILD/bin/openvpn"
    cp "$BUILD/openvpn-$OPENVPN_VERSION/COPYING" "$BUILD/licenses/OpenVPN-COPYING"
    cp "$BUILD/openvpn-$OPENVPN_VERSION/COPYRIGHT.GPL" "$BUILD/licenses/OpenVPN-GPL-2.0"
    printf '%s\n' "$BUILD_ID" > "$BUILD/openvpn-version"
fi
for LICENSE in OpenVPN-COPYING OpenVPN-GPL-2.0 OpenSSL-Apache-2.0; do
    [ -f "$BUILD/licenses/$LICENSE" ] || { echo "Missing $BUILD/licenses/$LICENSE; remove $BUILD to rebuild." >&2; exit 1; }
done
cat > "$BUILD/SOURCES" <<EOF
OpenVPN $OPENVPN_VERSION https://swupdate.openvpn.org/community/releases/openvpn-$OPENVPN_VERSION.tar.gz
SHA256 $OPENVPN_SHA256
OpenSSL $OPENSSL_VERSION https://github.com/openssl/openssl/releases/download/openssl-$OPENSSL_VERSION/openssl-$OPENSSL_VERSION.tar.gz
SHA256 $OPENSSL_SHA256
EOF
/usr/bin/otool -L "$BUILD/bin/openvpn"
printf 'Built %s\n' "$BUILD/bin/openvpn"
