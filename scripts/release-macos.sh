#!/usr/bin/env bash
# Builds a signed and notarized universal release of Offrecord for macOS and
# collects what goes on GitHub Releases in target/release-assets/:
#
#   Offrecord_<version>_universal.dmg              notarized, ticket stapled,
#                                                  laid out by scripts/dmg/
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
#
# Needs Python 3.11 or later as python3 (for dmgbuild) and minisign.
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

# Ejects a disk image. Right after mounting, Spotlight may still hold it
# ("Resource busy"), so it tries a few times before forcing it.
detach() {
  local attempt
  for attempt in 1 2 3 4 5; do
    hdiutil detach "$1" -quiet 2>/dev/null && return 0
    sleep "$attempt"
  done
  hdiutil detach "$1" -force -quiet
}

# What the package step sets up, taken down however the script ends.
tmp=""
keychain=""
keychain_password=""
mounted=""
cleanup() {
  if [[ -n "$mounted" ]]; then
    detach "$mounted" >/dev/null 2>&1 || true
  fi
  if [[ -n "$keychain" ]]; then
    security delete-keychain "$keychain" >/dev/null 2>&1 || true
  fi
  if [[ -n "$tmp" ]]; then
    rm -rf "$tmp"
  fi
}
trap cleanup EXIT

# dmgbuild lays out the disk image's window (scripts/dmg/) by writing the
# image's own Finder settings, without driving Finder. Pinned, in a Python
# environment of its own, made on the first run and again when the pins
# change. Wheels only: installing runs none of the packages' code.
dmgbuild_packages="dmgbuild==2.0.0 ds_store==1.3.4 mac_alias==2.2.4"
dmgbuild_env="${XDG_CACHE_HOME:-$HOME/Library/Caches}/offrecord-release/dmgbuild"
ensure_dmgbuild() {
  if "$dmgbuild_env/bin/python" -c 'import dmgbuild' >/dev/null 2>&1 &&
    [[ "$(cat "$dmgbuild_env/.packages" 2>/dev/null)" == "$dmgbuild_packages" ]]; then
    return 0
  fi
  python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' ||
    fail "dmgbuild needs Python 3.11 or later as python3 (brew install python)."
  rm -rf "$dmgbuild_env"
  python3 -m venv "$dmgbuild_env"
  # shellcheck disable=SC2086 # one word per pinned package
  "$dmgbuild_env/bin/pip" install --quiet --disable-pip-version-check --only-binary=:all: \
    $dmgbuild_packages || fail "couldn't install $dmgbuild_packages."
  printf '%s\n' "$dmgbuild_packages" >"$dmgbuild_env/.packages"
}

# CI hands the certificate over as a base64 .p12. A keychain of the
# script's own holds it while the bundler signs the app and codesign signs
# the disk image, and is deleted at the end. On a Mac the login keychain
# already has it.
use_certificate() {
  [[ -n "${APPLE_CERTIFICATE:-}" ]] || return 0
  [[ -n "${APPLE_CERTIFICATE_PASSWORD:-}" ]] || fail "APPLE_CERTIFICATE_PASSWORD is not set."
  keychain="$tmp/signing.keychain-db"
  keychain_password="$(uuidgen)"
  security create-keychain -p "$keychain_password" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$keychain_password" "$keychain"
  printf '%s' "$APPLE_CERTIFICATE" | base64 --decode >"$tmp/certificate.p12"
  security import "$tmp/certificate.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" \
    -T /usr/bin/codesign >/dev/null
  rm -f "$tmp/certificate.p12"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" \
    "$keychain" >/dev/null
  # Searched first, then the keychains searched before.
  local searched=() line
  while IFS= read -r line; do
    line="${line//\"/}"
    line="${line#"${line%%[![:space:]]*}"}"
    [[ -n "$line" ]] && searched+=("$line")
  done < <(security list-keychains -d user)
  security list-keychains -d user -s "$keychain" "${searched[@]}"
  # The bundler would otherwise import the certificate a second time.
  unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD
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
  ensure_dmgbuild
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
  # dmgbuild mounts the new image under its volume's name while it writes the
  # window's settings, which point at the picture inside it; with another
  # "Offrecord" mounted, the new one would be "Offrecord 1".
  local volume
  for volume in /Volumes/Offrecord "/Volumes/Offrecord "[0-9]*; do
    [[ ! -e "$volume" ]] || fail "'$volume' is mounted. Eject it first: the disk image is built under that name."
  done
  ensure_dmgbuild
  tmp="$(mktemp -d)"
  use_certificate

  # Signs the helpers and the app with the hardened runtime and
  # Entitlements.plist, notarizes the app and staples the ticket, and makes
  # the update archive and its signature.
  rm -rf "$bundle_dir"
  bun run --cwd apps/desktop tauri bundle --ci --target "$target" --bundles app \
    --config '{"bundle":{"createUpdaterArtifacts":true}}'

  local app="$bundle_dir/macos/Offrecord.app"
  local archive="$bundle_dir/macos/Offrecord.app.tar.gz"
  local dmg="$bundle_dir/dmg/Offrecord_${version}_universal.dmg"
  [[ -d "$app" && -f "$archive" && -f "$archive.sig" ]] ||
    fail "the bundler did not produce the app, the update archive and its signature."

  # The disk image: the notarized app next to an Applications shortcut, on
  # scripts/dmg/background.png. dmgbuild gets neither the secrets in the
  # environment nor an unlocked signing keychain.
  mkdir -p "$(dirname "$dmg")"
  if [[ -n "$keychain" ]]; then
    security lock-keychain "$keychain"
  fi
  env -i HOME="$HOME" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
    "$dmgbuild_env/bin/dmgbuild" -s scripts/dmg/settings.py \
    -D app="$app" \
    -D background="$root/scripts/dmg/background.png" \
    -D icon="$root/apps/desktop/src-tauri/icons/icon.icns" \
    Offrecord "$dmg"
  if [[ -n "$keychain" ]]; then
    security unlock-keychain -p "$keychain_password" "$keychain"
  fi
  # dmgbuild copies the app with ditto and doesn't check how that went:
  # check the copy inside before Apple sees it.
  mounted="$tmp/mount"
  mkdir -p "$mounted"
  hdiutil attach -nobrowse -readonly -mountpoint "$mounted" "$dmg" >/dev/null
  codesign --verify --deep --strict "$mounted/Offrecord.app" ||
    fail "the app inside the disk image fails its signature check."
  xcrun stapler validate "$mounted/Offrecord.app" >/dev/null ||
    fail "the app inside the disk image lost its notarization ticket."
  [[ -L "$mounted/Applications" ]] || fail "the disk image has no Applications shortcut."
  detach "$mounted"
  mounted=""
  codesign --sign "$APPLE_SIGNING_IDENTITY" --timestamp "$dmg"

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
  local comment
  printf '%s' "$pubkey" | base64 --decode >"$tmp/updater.pub"
  base64 --decode -i "$archive.sig" >"$tmp/archive.minisig"
  minisign -V -p "$tmp/updater.pub" -m "$archive" -x "$tmp/archive.minisig" >"$tmp/verified" 2>&1 ||
    fail "the update archive's signature does not match the public key in tauri.conf.json."
  comment="$(sed -n 's/^Trusted comment: //p' "$tmp/verified")"
  [[ $'\t'"$comment"$'\t' == *$'\t'"version:$version"$'\t'* ]] ||
    fail "the update signature is not bound to version $version."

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
