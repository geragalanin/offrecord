# shellcheck shell=bash
# Shared by the release scripts (scripts/release-*.sh); sourced, not run.
#
# Sets `root` (the repository) and `conf` (tauri.conf.json), and defines:
#   fail <message>                 print an error and exit
#   app_version                    the version in Cargo.toml ([workspace.package])
#   check_tag <tag> <version>      the tag must be v<version>
#   ffmpeg_config                  the bundler's options for macOS and Windows,
#                                  whose releases bring ffmpeg along
#   updater_pubkey                 the key installed apps check updates with
#   verify_update <file> <version> the file's .sig matches that key and is
#                                  bound to <version>

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
conf="$root/apps/desktop/src-tauri/tauri.conf.json"
# Apart from tauri.conf.json: every build needs all the programs its config
# lists, and development builds do without this one.
# shellcheck disable=SC2034 # used by the scripts that source this one
ffmpeg_config=(--config "$root/apps/desktop/src-tauri/tauri.ffmpeg.conf.json")

fail() {
  echo "error: $*" >&2
  exit 1
}

app_version() {
  cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
    jq -r '.packages[] | select(.name == "offrecord-desktop") | .version'
}

check_tag() {
  local tag="$1" version="$2"
  [[ -n "$tag" ]] || fail "give the tag (v$version)."
  [[ "$tag" == "v$version" ]] ||
    fail "the tag $tag does not match the app version $version (Cargo.toml, [workspace.package])."
}

# The public half of the updater key: plugins.updater.pubkey in
# tauri.conf.json, or OFFRECORD_UPDATER_PUBKEY for a dry run signed with a
# throwaway key.
updater_pubkey() {
  local key="${OFFRECORD_UPDATER_PUBKEY:-}"
  [[ -n "$key" ]] || key="$(jq -r '.plugins.updater.pubkey // ""' "$conf")"
  [[ -n "$key" ]] ||
    fail "plugins.updater.pubkey in tauri.conf.json is empty: add the updater public key (docs/development.md)."
  printf '%s' "$key"
}

# Installed apps check an update against the public key and accept it only
# when it was signed for the version latest.json announces
# (requireSignedVersion).
verify_update() {
  local file="$1" version="$2" dir comment
  [[ -f "$file" && -f "$file.sig" ]] || fail "$(basename "$file") or its .sig is missing."
  command -v minisign >/dev/null || fail "minisign is not installed."
  dir="$(mktemp -d)"
  updater_pubkey | base64 --decode >"$dir/updater.pub"
  base64 --decode <"$file.sig" >"$dir/update.minisig"
  if ! minisign -V -p "$dir/updater.pub" -m "$file" -x "$dir/update.minisig" >"$dir/verified" 2>&1; then
    cat "$dir/verified" >&2
    rm -rf "$dir"
    fail "the signature of $(basename "$file") does not match the updater public key."
  fi
  comment="$(sed -n 's/^Trusted comment: //p' "$dir/verified")"
  rm -rf "$dir"
  [[ $'\t'"$comment"$'\t' == *$'\t'"version:$version"$'\t'* ]] ||
    fail "the signature of $(basename "$file") is not bound to version $version."
}
