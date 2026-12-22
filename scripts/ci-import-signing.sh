#!/bin/sh
# Import the release signing certificate on a GitHub Actions macOS runner.
#
# Reads the PKCS#12 file (base64) and its password from the environment, puts
# them in a temporary keychain at the front of the search list, and writes
# NORTHSTAR_SIGN_IDENTITY and NORTHSTAR_SIGN_KEYCHAIN to $GITHUB_ENV for
# scripts/sign-app.sh. The workflows run it in a signing job on its own runner,
# where no build code has run; the job deletes the keychain when it ends.
set -eu
: "${NORTHSTAR_SIGNING_P12_BASE64:?Set the NORTHSTAR_SIGNING_P12_BASE64 secret}"
: "${NORTHSTAR_SIGNING_P12_PASSWORD:?Set the NORTHSTAR_SIGNING_P12_PASSWORD secret}"
: "${RUNNER_TEMP:?Run this on a GitHub Actions runner}"
: "${GITHUB_ENV:?Run this on a GitHub Actions runner}"
umask 077
KEYCHAIN="$RUNNER_TEMP/northstar-signing.keychain-db"
P12="$RUNNER_TEMP/northstar-signing.p12"
KEYCHAIN_PASSWORD=$(openssl rand -hex 32)
trap 'rm -f "$P12"' EXIT
printf '%s' "$NORTHSTAR_SIGNING_P12_BASE64" | base64 --decode > "$P12"
security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
security set-keychain-settings -lut 3600 "$KEYCHAIN"
security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
# -x makes the private key non-extractable, and the partition list leaves out
# apple-tool:, so `security export` cannot read the key without a prompt that
# no one can answer on a runner. codesign can still use it.
security import "$P12" -k "$KEYCHAIN" -f pkcs12 -P "$NORTHSTAR_SIGNING_P12_PASSWORD" -x -T /usr/bin/codesign >/dev/null
rm -f "$P12"
security set-key-partition-list -S apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN" >/dev/null
# On macOS 26 codesign reports "no identity found" for a keychain that is not on
# the search list, even when --keychain names it. Deleting the keychain takes it
# off the list again. xargs reads the quoted paths that `security` prints.
security list-keychains -d user | xargs security list-keychains -d user -s "$KEYCHAIN"
# A self-signed certificate is listed as not trusted; codesign still signs with it.
IDENTITIES=$(security find-identity -p codesigning "$KEYCHAIN" | awk '$1 ~ /^[0-9]+\)$/ && $2 ~ /^[0-9A-F]+$/ && length($2) == 40 { print $2 }' | sort -u)
COUNT=$(printf '%s\n' "$IDENTITIES" | grep -c . || true)
if [ "$COUNT" -ne 1 ]; then
    echo "Expected one code-signing identity in the certificate file, found $COUNT." >&2
    exit 1
fi
echo "Signing identity: $IDENTITIES"
echo "NORTHSTAR_SIGN_IDENTITY=$IDENTITIES" >> "$GITHUB_ENV"
echo "NORTHSTAR_SIGN_KEYCHAIN=$KEYCHAIN" >> "$GITHUB_ENV"
