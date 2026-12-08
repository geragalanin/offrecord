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
for tool in jq cargo bun dpkg-deb file; do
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

package() {
  [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] || fail "TAURI_SIGNING_PRIVATE_KEY is not set."
  rm -rf "$bundle_dir"
  bun run --cwd apps/desktop tauri bundle --ci --bundles appimage,deb \
    --config '{"bundle":{"createUpdaterArtifacts":true}}'

  local appimage="$bundle_dir/appimage/Offrecord_${version}_amd64.AppImage"
  local deb="$bundle_dir/deb/Offrecord_${version}_amd64.deb"
  local file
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
