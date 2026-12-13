#!/usr/bin/env bash
# Build Relay.app and a disk image for Apple silicon Macs, without installing anything.
set -euo pipefail

_relay_offline=false
for _relay_arg in "$@"; do
  case "$_relay_arg" in
    --offline) _relay_offline=true ;;
    -h|--help)
      printf 'Usage: %s [--offline]\n\n' "$0"
      printf '%s\n' \
        'Build Relay.app and Relay-<version>-arm64.dmg in dist/macos, without installing them.' \
        '--offline  Use only dependencies already cached by Cargo.' \
        '' \
        'Environment:' \
        '  RELAY_BUNDLE_ID          Bundle identifier (default io.github.relay-rdp.Relay).' \
        '  RELAY_CODESIGN_IDENTITY  A "Developer ID Application" identity; ad-hoc signing otherwise.' \
        '  RELAY_NOTARY_PROFILE     A notarytool keychain profile: notarize and staple the image.' \
        '  RELAY_OPENH264           The OpenH264 dylib (soname 8) to bundle; Homebrew'"'"'s by default.'
      exit 0 ;;
    *) printf 'Unknown option: %s\n' "$_relay_arg" >&2; exit 2 ;;
  esac
done

[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || {
  printf 'This package targets Apple silicon Macs; run it on one.\n' >&2
  exit 1
}
for _relay_command in cargo rustc codesign hdiutil iconutil qlmanage sips awk sed; do
  command -v "$_relay_command" >/dev/null || {
    printf 'Required build tool is missing: %s\n' "$_relay_command" >&2
    exit 1
  }
done

_relay_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
_relay_output="$_relay_root/dist/macos"
_relay_work="$_relay_root/target/macos-package"
_relay_bundle_id=${RELAY_BUNDLE_ID:-io.github.relay-rdp.Relay}
_relay_min_macos=12.0

# Read only the package section, not dependency or release-profile versions.
_relay_version=$(awk '
  /^\[package\]$/ { package_section=1; next }
  package_section && /^\[/ { exit }
  package_section && /^version[[:space:]]*=/ { split($0, parts, "\""); print parts[2]; exit }
' "$_relay_root/Cargo.toml")
[[ $_relay_version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  printf 'Unsupported package version in Cargo.toml: %s\n' "$_relay_version" >&2
  exit 1
}
[[ -f $_relay_root/crates/russsh/Cargo.toml ]] || {
  printf 'crates/russsh is empty. Run: git submodule update --init\n' >&2
  exit 1
}

# H.264 decodes through VideoToolbox; OpenH264 is the software fallback, bundled when available.
_relay_codec=${RELAY_OPENH264:-}
if [[ -z $_relay_codec ]]; then
  for _relay_candidate in /opt/homebrew/lib/libopenh264.8.dylib /usr/local/lib/libopenh264.8.dylib; do
    [[ -f $_relay_candidate ]] && { _relay_codec=$_relay_candidate; break; }
  done
fi
if [[ -n $_relay_codec && ! -f $_relay_codec ]]; then
  printf 'RELAY_OPENH264 does not name a file: %s\n' "$_relay_codec" >&2
  exit 1
fi
[[ -n $_relay_codec ]] || printf 'Note: OpenH264 not found (brew install openh264); the app will rely on VideoToolbox alone.\n' >&2

cargo_args=(build --release --locked)
$_relay_offline && cargo_args+=(--offline)
(cd -- "$_relay_root" && MACOSX_DEPLOYMENT_TARGET=$_relay_min_macos cargo "${cargo_args[@]}")

rm -rf -- "$_relay_work"
_relay_app="$_relay_work/Relay.app"
mkdir -p -- "$_relay_app/Contents/MacOS" "$_relay_app/Contents/Resources" "$_relay_output"
install -m 755 "$_relay_root/target/release/relay" "$_relay_app/Contents/MacOS/relay"
sed -e "s|@VERSION@|$_relay_version|g" \
    -e "s|@BUNDLE_ID@|$_relay_bundle_id|g" \
    -e "s|@MIN_MACOS@|$_relay_min_macos|g" \
  "$_relay_root/packaging/macos/Info.plist.in" > "$_relay_app/Contents/Info.plist"
printf 'APPL????' > "$_relay_app/Contents/PkgInfo"

# The icon: the shared SVG rendered by Quick Look, then scaled into an iconset.
_relay_iconset="$_relay_work/relay.iconset"
mkdir -p -- "$_relay_iconset"
if qlmanage -t -s 1024 -o "$_relay_work" "$_relay_root/packaging/common/relay.svg" >/dev/null 2>&1 \
  && [[ -f $_relay_work/relay.svg.png ]]; then
  for _relay_size in 16 32 128 256 512; do
    sips -z $_relay_size $_relay_size "$_relay_work/relay.svg.png" \
      --out "$_relay_iconset/icon_${_relay_size}x${_relay_size}.png" >/dev/null
    sips -z $((_relay_size * 2)) $((_relay_size * 2)) "$_relay_work/relay.svg.png" \
      --out "$_relay_iconset/icon_${_relay_size}x${_relay_size}@2x.png" >/dev/null
  done
  iconutil -c icns -o "$_relay_app/Contents/Resources/relay.icns" "$_relay_iconset"
else
  printf 'Note: could not render the icon; the app uses the generic one.\n' >&2
fi

_relay_licenses="$_relay_app/Contents/Resources/licenses"
mkdir -p -- "$_relay_licenses"
install -m 644 "$_relay_root/LICENSE-MIT" "$_relay_root/LICENSE-APACHE" "$_relay_licenses/"
install -m 644 "$_relay_root/assets/fonts/OFL.txt" "$_relay_licenses/IBM-Plex-OFL.txt"
if [[ -n $_relay_codec ]]; then
  mkdir -p -- "$_relay_app/Contents/Frameworks" "$_relay_licenses/openh264"
  install -m 644 "$_relay_codec" "$_relay_app/Contents/Frameworks/libopenh264.8.dylib"
  install_name_tool -id @rpath/libopenh264.8.dylib "$_relay_app/Contents/Frameworks/libopenh264.8.dylib" 2>/dev/null
  _relay_codec_license=$(cd -- "$(dirname -- "$(readlink -f -- "$_relay_codec")")/.." && pwd -P)/LICENSE
  if [[ -f $_relay_codec_license ]]; then
    install -m 644 "$_relay_codec_license" "$_relay_licenses/openh264/LICENSE"
  else
    printf 'Note: no LICENSE found beside %s; add OpenH264'"'"'s BSD license before distributing.\n' "$_relay_codec" >&2
  fi
fi

# Sign the library, then the app around it. Developer ID builds get the hardened runtime,
# which notarization requires.
if [[ -n ${RELAY_CODESIGN_IDENTITY:-} ]]; then
  _relay_sign=(codesign --force --timestamp --options runtime --sign "$RELAY_CODESIGN_IDENTITY")
  _relay_entitlements=(--entitlements "$_relay_root/packaging/macos/entitlements.plist")
else
  _relay_sign=(codesign --force --sign -)
  _relay_entitlements=()
fi
if [[ -f $_relay_app/Contents/Frameworks/libopenh264.8.dylib ]]; then
  "${_relay_sign[@]}" "$_relay_app/Contents/Frameworks/libopenh264.8.dylib"
fi
# (`${a[@]+…}` because macOS's bash 3.2 treats an empty array as unset under `set -u`.)
"${_relay_sign[@]}" ${_relay_entitlements[@]+"${_relay_entitlements[@]}"} "$_relay_app"
codesign --verify --strict "$_relay_app"

_relay_dmg="$_relay_output/Relay-$_relay_version-arm64.dmg"
_relay_staging="$_relay_work/dmg"
mkdir -p -- "$_relay_staging"
cp -R "$_relay_app" "$_relay_staging/"
ln -s /Applications "$_relay_staging/Applications"
rm -f -- "$_relay_dmg"
hdiutil create -quiet -volname "Relay $_relay_version" -srcfolder "$_relay_staging" \
  -fs HFS+ -format UDZO "$_relay_dmg"
if [[ -n ${RELAY_CODESIGN_IDENTITY:-} ]]; then
  codesign --force --timestamp --sign "$RELAY_CODESIGN_IDENTITY" "$_relay_dmg"
fi
if [[ -n ${RELAY_NOTARY_PROFILE:-} ]]; then
  [[ -n ${RELAY_CODESIGN_IDENTITY:-} ]] || {
    printf 'Notarization needs RELAY_CODESIGN_IDENTITY too.\n' >&2
    exit 1
  }
  xcrun notarytool submit "$_relay_dmg" --keychain-profile "$RELAY_NOTARY_PROFILE" --wait
  xcrun stapler staple "$_relay_dmg"
fi

rm -rf -- "$_relay_output/Relay.app"
cp -R "$_relay_app" "$_relay_output/"
printf 'Built %s\n' "$_relay_output/Relay.app" "$_relay_dmg"
