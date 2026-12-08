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
set -euo pipefail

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
codesign --force --deep --timestamp=none -s "$identity" "$app"
codesign -dv "$app" 2>&1 | grep -m1 -E '^(Authority|Signature)=' >&2 || true
