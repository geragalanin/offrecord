#!/usr/bin/env bash
# Builds the Linux release of Offrecord (x86_64) and collects what goes on
# GitHub Releases in target/release-assets/:
#
#   Offrecord_<version>_amd64.AppImage        the download; replaces itself
#                                             when it updates
#   Offrecord_<version>_amd64.AppImage.sig    its updater signature
#   Offrecord_<version>_amd64.deb             for apt, which installs ffmpeg
#                                             with it; updates ask for the
#                                             password (dpkg runs as root)
#   Offrecord_<version>_amd64.deb.sig         its updater signature
#
# Usage: scripts/release-linux.sh build <tag>     compile (needs no secrets)
#        scripts/release-linux.sh package <tag>   bundle, sign the updates, check
#        scripts/release-linux.sh all <tag>       both
#
# The release workflow builds on the oldest Ubuntu Offrecord supports
# (22.04): an AppImage runs where glibc is as new or newer. Environment for
# `package`: TAURI_SIGNING_PRIVATE_KEY (contents or path) and
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD, the updater key. Needs the packages in
# docs/development.md ("Prerequisites"); with minisign it also checks
# the update signatures.
set -euo pipefail

phase="${1:-}"
tag="${2:-}"
# shellcheck source-path=SCRIPTDIR source=release-common.sh
source "$(dirname "$0")/release-common.sh"
bundle_dir="$root/target/release/bundle"
out="$root/target/release-assets"

case "$phase" in
  build | package | all) ;;
  *) fail "usage: scripts/release-linux.sh build|package|all <tag>" ;;
esac
[[ "$(uname)" == "Linux" ]] || fail "Linux releases are built on Linux."
[[ "$(uname -m)" == "x86_64" ]] || fail "Linux releases are built on x86_64."
for tool in jq cargo bun dpkg dpkg-deb file; do
  command -v "$tool" >/dev/null || fail "$tool is not installed."
done

cd "$root"
version="$(app_version)"
check_tag "$tag" "$version"
updater_pubkey >/dev/null

build() {
  # Turns on the updater in this build (src-tauri/src/updates.rs).
  export OFFRECORD_UPDATES=1
  bun run --cwd apps/desktop tauri build --ci --no-bundle
}

# The bundler writes the package type into the executable of each package;
# updates.rs reads it to choose how to update (in place, or through dpkg).
check_marker() {
  local exe="$1" kind="$2"
  [[ -f "$exe" ]] || fail "$exe is missing."
  grep -aq "__TAURI_BUNDLE_TYPE_VAR_$kind" "$exe" ||
    fail "$(basename "$exe") in the $kind package doesn't know its package type."
}

# Debian's version for an app version. Debian sorts 0.2.0-rc.1 after 0.2.0, so
# the final release would look like a downgrade to whoever has the pre-release.
# A tilde sorts before everything, even the end: 0.2.0~rc.1 comes before 0.2.0.
deb_version() {
  case "$1" in
    *-*) printf '%s~%s' "${1%%-*}" "${1#*-}" ;;
    *) printf '%s' "$1" ;;
  esac
}

# Tauri writes the app version into the .deb as it is and has no option for
# another one, so a pre-release's package is packed again with Debian's
# version, and signed again. The file keeps the app version in its name (GitHub
# doesn't keep a tilde there), and so does the signature, which the updater
# compares with latest.json.
fix_deb_version() {
  local deb="$1" dir
  dir="$(mktemp -d)"
  dpkg-deb -R "$deb" "$dir/deb"
  sed -i "s/^Version: .*/Version: $(deb_version "$version")/" "$dir/deb/DEBIAN/control"
  # gzip, as Tauri packs it: Ubuntu's dpkg-deb would choose zstd, which
  # Debian 11 can't open.
  dpkg-deb --root-owner-group -Zgzip -b "$dir/deb" "$deb"
  rm -rf "$dir" "$deb.sig"
  (
    # The bundler takes the key or its path from one variable, the signer from two.
    if [[ -f "$TAURI_SIGNING_PRIVATE_KEY" ]]; then
      export TAURI_SIGNING_PRIVATE_KEY_PATH="$TAURI_SIGNING_PRIVATE_KEY"
      unset TAURI_SIGNING_PRIVATE_KEY
    fi
    bun run --cwd apps/desktop tauri signer sign --app-version "$version" "$deb"
  )
}

package() {
  [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] || fail "TAURI_SIGNING_PRIVATE_KEY is not set."
  rm -rf "$bundle_dir"
  bun run --cwd apps/desktop tauri bundle --ci --bundles appimage,deb \
    --config '{"bundle":{"createUpdaterArtifacts":true}}'

  local appimage="$bundle_dir/appimage/Offrecord_${version}_amd64.AppImage"
  local deb="$bundle_dir/deb/Offrecord_${version}_amd64.deb"
  local file
  if [[ "$version" == *-* ]]; then
    [[ -f "$deb" ]] || fail "the bundler did not produce $(basename "$deb")."
    fix_deb_version "$deb"
  fi
  for file in "$appimage" "$deb"; do
    [[ -f "$file" && -f "$file.sig" ]] ||
      fail "the bundler did not produce $(basename "$file") and its signature."
  done

  echo "Checking the release..."
  local tmp info
  tmp="$(mktemp -d)"
  # Outputs are read whole before matching: `grep -q` in a pipe can end the
  # pipe early and fail it under pipefail.
  info="$(file -b "$appimage")"
  [[ "$info" == *"ELF 64-bit"*"x86-64"* ]] || fail "the AppImage is not an x86-64 executable: $info"
  [[ -x "$appimage" ]] || fail "the AppImage is not executable."
  # Extracting runs the AppImage's own runtime, without FUSE.
  (cd "$tmp" && "$appimage" --appimage-extract >/dev/null)
  check_marker "$tmp/squashfs-root/usr/bin/offrecord-desktop" APP
  for file in offrecord-host offrecord-mcp; do
    [[ -x "$tmp/squashfs-root/usr/bin/$file" ]] || fail "the AppImage lacks $file."
  done
  info="$(find "$tmp/squashfs-root" -path '*/extension/manifest.json')"
  [[ -n "$info" ]] || fail "the AppImage lacks the Chrome extension."

  info="$(dpkg-deb -f "$deb" Depends)"
  [[ ", $info," == *", ffmpeg,"* ]] || fail "the .deb does not depend on ffmpeg: $info"
  info="$(dpkg-deb -f "$deb" Version)"
  [[ "$info" == "$(deb_version "$version")" ]] || fail "the .deb has the version $info."
  if [[ "$version" == *-* ]]; then
    dpkg --compare-versions "$info" lt "${version%%-*}" ||
      fail "Debian sorts the .deb's version $info after ${version%%-*}."
  fi
  dpkg-deb -x "$deb" "$tmp/deb"
  check_marker "$tmp/deb/usr/bin/offrecord-desktop" DEB
  for file in offrecord-host offrecord-mcp; do
    [[ -x "$tmp/deb/usr/bin/$file" ]] || fail "the .deb lacks $file."
  done
  info="$(find "$tmp/deb" -path '*/extension/manifest.json')"
  [[ -n "$info" ]] || fail "the .deb lacks the Chrome extension."
  rm -rf "$tmp"

  # The workflow checks every update signature again when it writes
  # latest.json; Ubuntu 22.04 has no minisign package.
  if command -v minisign >/dev/null; then
    verify_update "$appimage" "$version"
    verify_update "$deb" "$version"
  fi

  rm -rf "$out"
  mkdir -p "$out"
  for file in "$appimage" "$appimage.sig" "$deb" "$deb.sig"; do
    cp "$file" "$out/"
  done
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
