#!/usr/bin/env bash
# Checks the update files of a release and writes the latest.json that
# installed apps read to find them.
#
# Usage: scripts/release-manifest.sh <tag> <folder>
#
# <folder> holds what the platform jobs of the release workflow collected
# (scripts/release-macos.sh, -linux.sh, -windows.sh). Every update must be
# signed with the updater key (plugins.updater.pubkey in tauri.conf.json) for
# this version. RELEASE_PLATFORMS lists the platforms whose files must be
# there (default: "macos linux windows"); files of others are taken too.
#
#   latest.json key     file                                  installed from
#   darwin-aarch64      Offrecord_<v>_universal.app.tar.gz    the .dmg
#   darwin-x86_64       the same archive
#   linux-x86_64        Offrecord_<v>_amd64.AppImage          the AppImage
#   linux-x86_64-deb    Offrecord_<v>_amd64.deb               the .deb
#   windows-x86_64      Offrecord_<v>_x64-setup.exe           the installer
#
# The updater looks for "<os>-<arch>-<package>" first, then "<os>-<arch>":
# an app installed from the .deb gets the .deb, any other the plain key.
set -euo pipefail

tag="${1:-}"
dir="${2:-}"
# shellcheck source-path=SCRIPTDIR source=release-common.sh
source "$(dirname "$0")/release-common.sh"

[[ -n "$tag" && -d "$dir" ]] || fail "usage: scripts/release-manifest.sh <tag> <folder>"
version="${tag#v}"
[[ "$tag" == "v$version" && -n "$version" ]] || fail "the tag must be v<version>, not $tag."
repo="${GITHUB_REPOSITORY:-geragalanin/offrecord}"
required=" ${RELEASE_PLATFORMS:-macos linux windows} "

platforms='{}'
# add <platform> <download> <update> <key>...: checks the update file and puts
# it, with its signature, under each latest.json key.
add() {
  local platform="$1" download="$2" update="$3"
  shift 3
  local found=0
  [[ -f "$dir/$download" && -f "$dir/$update" ]] && found=1
  if [[ $found -eq 0 ]]; then
    local files="$download"
    [[ "$update" == "$download" ]] || files="$download or $update"
    [[ "$required" != *" $platform "* ]] || fail "$platform: $files is missing in $dir."
    echo "$platform: no files, left out." >&2
    return 0
  fi
  verify_update "$dir/$update" "$version"
  local key
  for key in "$@"; do
    platforms="$(jq -c \
      --arg key "$key" \
      --arg url "https://github.com/$repo/releases/download/$tag/$update" \
      --arg signature "$(cat "$dir/$update.sig")" \
      '. + {($key): {url: $url, signature: $signature}}' <<<"$platforms")"
  done
  echo "$platform: $update checked." >&2
}

add macos "Offrecord_${version}_universal.dmg" "Offrecord_${version}_universal.app.tar.gz" \
  darwin-aarch64 darwin-x86_64
add linux "Offrecord_${version}_amd64.AppImage" "Offrecord_${version}_amd64.AppImage" linux-x86_64
add linux "Offrecord_${version}_amd64.deb" "Offrecord_${version}_amd64.deb" linux-x86_64-deb
add windows "Offrecord_${version}_x64-setup.exe" "Offrecord_${version}_x64-setup.exe" windows-x86_64

[[ "$platforms" != '{}' ]] || fail "no update files in $dir."
jq -n \
  --arg version "$version" \
  --arg notes "https://github.com/$repo/releases/tag/$tag" \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --argjson platforms "$platforms" \
  '{version: $version, notes: $notes, pub_date: $pub_date, platforms: $platforms}' >"$dir/latest.json"
cat "$dir/latest.json"
