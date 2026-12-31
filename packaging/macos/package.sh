#!/usr/bin/env bash
set -euo pipefail
: "${VERSION:?Set VERSION to the workspace version}"
bin=${1:-target/release}
work=$(mktemp -d)
keychain="$work/signing.keychain-db"
cleanup() {
  if [[ -f "$keychain" ]]; then security delete-keychain "$keychain"; fi
  rm -rf "$work"
}
trap cleanup EXIT
app="$work/image/AeroCast.app"
contents="$app/Contents"
plist="$contents/Info.plist"
dmg="target/dist/AeroCast-$VERSION-macos-$(uname -m).dmg"
mkdir -p target/dist "$contents/MacOS" "$contents/Resources"
install -m755 "$bin/aerocast" "$bin/aerocast-daemon" "$contents/MacOS/"
cp packaging/macos/Info.plist "$plist"
plutil -insert CFBundleShortVersionString -string "${VERSION%%-*}" "$plist"
plutil -insert CFBundleVersion -string "${GITHUB_RUN_NUMBER:-1}" "$plist"
plutil -lint "$plist"
iconutil -c icns target/icons/AeroCast.iconset -o "$contents/Resources/AeroCast.icns"
ln -s /Applications "$work/image/Applications"

sign=(--sign -)
if [[ -n "${MAC_CERTIFICATE_BASE64:-}${MAC_CERTIFICATE_PASSWORD:-}" ]]; then
  : "${MAC_CERTIFICATE_BASE64:?}" "${MAC_CERTIFICATE_PASSWORD:?}"
  umask 077
  password=$(openssl rand -hex 32)
  printf '%s' "$MAC_CERTIFICATE_BASE64" | base64 -D > "$work/cert.p12"
  security create-keychain -p "$password" "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security import "$work/cert.p12" -k "$keychain" -P "$MAC_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
  identity=$(security find-identity -v -p codesigning "$keychain" | awk '/Developer ID Application:/ {print $2; exit}')
  sign=(--keychain "$keychain" --sign "${identity:?No Developer ID Application identity}" --timestamp --options runtime)
  umask 022
fi
codesign --force "${sign[@]}" "$contents/MacOS/aerocast"
codesign --force "${sign[@]}" --entitlements packaging/macos/entitlements.plist "$app"
codesign --verify --deep --strict --verbose "$app"
hdiutil create -ov -volname AeroCast -fs HFS+ -srcfolder "$work/image" -format UDZO "$dmg"
if [[ -n "${MAC_CERTIFICATE_BASE64:-}" ]]; then
  codesign --force --keychain "$keychain" --sign "$identity" --timestamp "$dmg"
  codesign --verify --verbose "$dmg"
fi
if [[ -n "${MAC_NOTARY_KEY_BASE64:-}${MAC_NOTARY_KEY_ID:-}${MAC_NOTARY_ISSUER:-}" ]]; then
  : "${MAC_CERTIFICATE_BASE64:?Notarization requires Developer ID signing}"
  : "${MAC_NOTARY_KEY_BASE64:?}" "${MAC_NOTARY_KEY_ID:?}" "${MAC_NOTARY_ISSUER:?}"
  umask 077
  printf '%s' "$MAC_NOTARY_KEY_BASE64" | base64 -D > "$work/auth.p8"
  xcrun notarytool submit "$dmg" --key "$work/auth.p8" --key-id "$MAC_NOTARY_KEY_ID" \
    --issuer "$MAC_NOTARY_ISSUER" --wait
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
fi
