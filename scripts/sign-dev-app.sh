#!/usr/bin/env bash
# Signs a local build of Offrecord.app so macOS keeps its permissions (System
# Audio Recording, Microphone, Screen Recording) and keychain access across
# rebuilds. Usage: scripts/sign-dev-app.sh [path/to/Offrecord.app]
#
# macOS remembers those grants by code signature. An ad-hoc signature changes
# with every build, so each build counts as a new app: permissions have to be
# allowed again and the keychain asks for the password before the app can
# read an API key. A certificate signature stays the same from build to build.
#
# Identity: $OFFRECORD_SIGN_IDENTITY if set (a name or SHA-1 hash from
# `security find-identity -v -p codesigning`), else the first Developer ID
# Application certificate (then local builds and released ones count as the
# same app), else the first Apple Development one, else ad hoc. The private
# key never leaves the keychain; nothing here is committed or uploaded.
#
# Like a release, the build gets the hardened runtime and the release
# entitlements, so it is allowed exactly what a notarized build is (no
# microphone without the audio-input entitlement, for example).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
entitlements="$root/apps/desktop/src-tauri/Entitlements.plist"
app="${1:-target/debug/bundle/macos/Offrecord.app}"
if [[ ! -d "$app" ]]; then
  echo "No app at $app" >&2
  exit 1
fi

identity="${OFFRECORD_SIGN_IDENTITY:-}"
if [[ -z "$identity" ]]; then
  identities="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  for kind in "Developer ID Application" "Apple Development"; do
    identity="$(awk -v kind="\"$kind: " 'index($0, kind) { print $2; exit }' <<<"$identities")"
    [[ -n "$identity" ]] && break
  done
fi
if [[ -z "$identity" ]]; then
  echo "No signing certificate found: signing ad hoc, so macOS asks again after every build." >&2
  identity="-"
fi

# No timestamp: it only matters for distribution and needs the network.
sign() {
  codesign --force --timestamp=none --options runtime --entitlements "$entitlements" \
    -s "$identity" "$1"
}
# Inside out: the helpers next to the app's executable (ffmpeg only when the
# build brings it along), then the app.
for helper in offrecord-host offrecord-mcp ffmpeg ffprobe; do
  if [[ -f "$app/Contents/MacOS/$helper" ]]; then
    sign "$app/Contents/MacOS/$helper"
  fi
done
sign "$app"
codesign -dv "$app" 2>&1 | grep -m1 -E '^(Authority|Signature)=' >&2 || true
