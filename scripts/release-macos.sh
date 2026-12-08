#!/usr/bin/env bash
# Builds a signed and notarized universal release of Offrecord for macOS and
# collects what goes on GitHub Releases in target/release-assets/:
#
#   Offrecord_<version>_universal.dmg              notarized, ticket stapled
#   Offrecord_<version>_universal.app.tar.gz       update archive
#   Offrecord_<version>_universal.app.tar.gz.sig   its updater signature
#   latest.json                                    what installed apps read
#
# Usage: scripts/release-macos.sh build <tag>     compile (needs no secrets)
#        scripts/release-macos.sh package <tag>   sign, notarize, check, collect
#        scripts/release-macos.sh all <tag>       both
#
# The tag is v<version>, the version in Cargo.toml ([workspace.package]).
# The release workflow (.github/workflows/release.yml) runs the two steps
# apart, so code that runs while compiling (build scripts) never sees the
# signing keys. A maintainer can run `all` on a Mac. Environment for
# `package` (docs/development.md, "Releases"):
#
#   APPLE_SIGNING_IDENTITY        "Developer ID Application: <name> (<team>)"
#   APPLE_CERTIFICATE             that certificate as a base64 .p12, with
#   APPLE_CERTIFICATE_PASSWORD    its password (CI); without them the
#                                 identity is taken from the keychain
#   APPLE_API_KEY                 notarization with an App Store Connect API
#   APPLE_API_ISSUER              key: key id, issuer id and the path of the
#   APPLE_API_KEY_PATH            AuthKey_<key id>.p8 file
#   APPLE_ID, APPLE_PASSWORD,     or with an Apple ID, an app-specific
#   APPLE_TEAM_ID                 password and the team id
#   TAURI_SIGNING_PRIVATE_KEY     the updater private key (contents or path)
#   TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#   GITHUB_REPOSITORY             owner/name for download URLs (set in CI)
set -euo pipefail

phase="${1:-}"
tag="${2:-}"
root="$(cd "$(dirname "$0")/.." && pwd)"
conf="$root/apps/desktop/src-tauri/tauri.conf.json"
target="universal-apple-darwin"
bundle_dir="$root/target/$target/release/bundle"
out="$root/target/release-assets"
repo="${GITHUB_REPOSITORY:-geragalanin/offrecord}"

fail() {
  echo "error: $*" >&2
  exit 1
}

case "$phase" in
  build | package | all) ;;
  *) fail "usage: scripts/release-macos.sh build|package|all <tag>" ;;
esac
[[ "$(uname)" == "Darwin" ]] || fail "macOS releases are built on a Mac."
for tool in jq cargo bun xcrun; do
  command -v "$tool" >/dev/null || fail "$tool is not installed."
done

cd "$root"
version="$(cargo metadata --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "offrecord-desktop") | .version')"
[[ -n "$tag" ]] || fail "give the tag (v$version)."
[[ "$tag" == "v$version" ]] ||
  fail "the tag $tag does not match the app version $version (Cargo.toml, [workspace.package])."
pubkey="$(jq -r '.plugins.updater.pubkey // ""' "$conf")"
[[ -n "$pubkey" ]] ||
  fail "plugins.updater.pubkey in tauri.conf.json is empty: add the updater public key (docs/development.md)."

build() {
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  # Turns on the updater in this build (src-tauri/src/updates.rs).
  export OFFRECORD_UPDATES=1
  bun run --cwd apps/desktop tauri build --ci --target "$target" --no-bundle
}

# Submits a file to Apple's notary service and waits for the verdict.
notarize() {
  local file="$1" result id status
  local auth=()
  if [[ -n "${APPLE_API_KEY:-}" ]]; then
    auth=(--key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER")
  else
    auth=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID")
  fi
  result="$(xcrun notarytool submit "$file" "${auth[@]}" --wait --output-format json)"
  id="$(jq -r '.id' <<<"$result")"
  status="$(jq -r '.status' <<<"$result")"
  if [[ "$status" != "Accepted" ]]; then
    xcrun notarytool log "$id" "${auth[@]}" >&2 || true
    fail "notarization of $(basename "$file") ended as $status."
  fi
}

package() {
  [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]] || fail "APPLE_SIGNING_IDENTITY is not set."
  [[ "$APPLE_SIGNING_IDENTITY" == "Developer ID Application:"* ]] ||
    fail "APPLE_SIGNING_IDENTITY must be a Developer ID Application certificate."
  # The bundler notarizes with an Apple ID when all three are set, else with
  # an API key, and quietly skips notarization when neither is complete.
  if [[ -n "${APPLE_API_KEY:-}" ]]; then
    [[ -n "${APPLE_API_ISSUER:-}" && -f "${APPLE_API_KEY_PATH:-}" ]] ||
      fail "notarizing with an API key needs APPLE_API_ISSUER and APPLE_API_KEY_PATH (the .p8 file)."
    unset APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
  else
    [[ -n "${APPLE_ID:-}" && -n "${APPLE_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]] ||
      fail "set APPLE_API_KEY, APPLE_API_ISSUER and APPLE_API_KEY_PATH, or APPLE_ID, APPLE_PASSWORD and APPLE_TEAM_ID, to notarize."
    unset APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH
  fi
  [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] || fail "TAURI_SIGNING_PRIVATE_KEY is not set."
  command -v minisign >/dev/null || fail "minisign is not installed (brew install minisign)."

  # Signs the helpers and the app with the hardened runtime and
  # Entitlements.plist, notarizes the app and staples the ticket, makes the
  # update archive and its signature, and the disk image. CI=true makes the
  # disk image the same everywhere: without it the bundler arranges the
  # window through Finder scripting, which asks for Automation access.
  rm -rf "$bundle_dir"
  CI=true bun run --cwd apps/desktop tauri bundle --ci --target "$target" --bundles app,dmg \
    --config '{"bundle":{"createUpdaterArtifacts":true}}'

  local app="$bundle_dir/macos/Offrecord.app"
  local archive="$bundle_dir/macos/Offrecord.app.tar.gz"
  local dmgs=("$bundle_dir"/dmg/*.dmg)
  local dmg="${dmgs[0]}"
  [[ -d "$app" && -f "$archive" && -f "$archive.sig" && -f "$dmg" ]] ||
    fail "the bundler did not produce the app, the update archive and the disk image."

  # The disk image is what people download: notarize it too and staple the
  # ticket, so Gatekeeper accepts it even offline.
  notarize "$dmg"
  xcrun stapler staple "$dmg"

  echo "Checking the release..."
  # Outputs are read whole before matching: `grep -q` in a pipe can end the
  # pipe early and fail it under pipefail.
  codesign --verify --deep --strict "$app"
  local exe info archs
  for exe in "$app"/Contents/MacOS/*; do
    info="$(codesign -dvv "$exe" 2>&1)"
    [[ "$info" =~ flags=0x[0-9a-f]+\([^\)]*runtime ]] || fail "$(basename "$exe") lacks the hardened runtime."
    [[ "$info" == *$'\n'"Authority=Developer ID Application:"* ]] ||
      fail "$(basename "$exe") is not signed with the Developer ID."
    [[ "$info" == *$'\n'"Timestamp="* ]] || fail "$(basename "$exe") has no secure timestamp."
    archs="$(lipo -archs "$exe")"
    [[ "$archs" == *x86_64* && "$archs" == *arm64* ]] || fail "$(basename "$exe") is not universal."
  done
  info="$(codesign -d --entitlements - --xml "$app" 2>/dev/null)"
  [[ "$info" == *"com.apple.security.device.audio-input"* ]] ||
    fail "the app lacks the audio-input entitlement."
  # Code outside Contents/MacOS would need its own signature.
  local file
  while IFS= read -r -d '' file; do
    [[ "$(file -b "$file")" != *Mach-O* ]] ||
      fail "unexpected executable code in the bundle: ${file#"$app"/}"
  done < <(find "$app/Contents" -type f ! -path "*/Contents/MacOS/*" -print0)
  xcrun stapler validate "$app"
  xcrun stapler validate "$dmg"
  info="$(spctl --assess --type execute --verbose=4 "$app" 2>&1 || true)"
  echo "$info"
  [[ "$info" == *"source=Notarized Developer ID"* ]] ||
    fail "Gatekeeper does not accept the app as notarized."
  info="$(spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg" 2>&1 || true)"
  echo "$info"
  [[ "$info" == *"source=Notarized Developer ID"* ]] ||
    fail "Gatekeeper does not accept the disk image as notarized."

  # Installed apps check updates against the public key in tauri.conf.json,
  # and only accept an archive signed for the version latest.json announces.
  local tmp comment
  tmp="$(mktemp -d)"
  printf '%s' "$pubkey" | base64 --decode >"$tmp/updater.pub"
  base64 --decode -i "$archive.sig" >"$tmp/archive.minisig"
  minisign -V -p "$tmp/updater.pub" -m "$archive" -x "$tmp/archive.minisig" >"$tmp/verified" 2>&1 ||
    fail "the update archive's signature does not match the public key in tauri.conf.json."
  comment="$(sed -n 's/^Trusted comment: //p' "$tmp/verified")"
  [[ $'\t'"$comment"$'\t' == *$'\t'"version:$version"$'\t'* ]] ||
    fail "the update signature is not bound to version $version."
  rm -rf "$tmp"

  rm -rf "$out"
  mkdir -p "$out"
  local name="Offrecord_${version}_universal"
  cp "$dmg" "$out/$name.dmg"
  cp "$archive" "$out/$name.app.tar.gz"
  cp "$archive.sig" "$out/$name.app.tar.gz.sig"
  # One universal archive serves both architectures.
  jq -n \
    --arg version "$version" \
    --arg notes "https://github.com/$repo/releases/tag/$tag" \
    --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    --arg url "https://github.com/$repo/releases/download/$tag/$name.app.tar.gz" \
    --arg signature "$(cat "$archive.sig")" \
    '{version: $version, notes: $notes, pub_date: $pub_date, platforms: {
      "darwin-aarch64": {url: $url, signature: $signature},
      "darwin-x86_64": {url: $url, signature: $signature}}}' >"$out/latest.json"
  echo "Release assets for $tag:"
  ls -l "$out"
}

case "$phase" in
  build) build ;;
  package) package ;;
  all)
    build
    package
    ;;
esac
