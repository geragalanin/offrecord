#!/usr/bin/env bash
# Builds the helper binaries the desktop app ships with (native messaging
# host, MCP server) and the browser extension, and puts them where Tauri's
# bundler expects them. Usage: scripts/prepare-sidecars.sh [debug|release]
#
# The target is the one `tauri build --target ...` passes in
# TAURI_ENV_TARGET_TRIPLE, else this machine's. For universal-apple-darwin
# (the release build) the helpers are built for both architectures: Cargo
# needs each one while compiling the app for that architecture, the bundler
# needs both joined into one universal file.
set -euo pipefail

profile="${1:-release}"
root="$(cd "$(dirname "$0")/.." && pwd)"
host="$(rustc -vV | sed -n 's/^host: //p')"
target="${TAURI_ENV_TARGET_TRIPLE:-$host}"
bin_dir="$root/apps/desktop/src-tauri/binaries"
names=(offrecord-host offrecord-mcp)
ext=""
case "$target" in *windows*) ext=".exe" ;; esac

cd "$root"
flags=(-p offrecord-host -p offrecord-mcp)
[ "$profile" = "release" ] && flags+=(--release)
profile_dir="debug"
[ "$profile" = "release" ] && profile_dir="release"

# Builds for one target and copies the helpers as <name>-<target>.
build() {
  local triple="$1" out
  if [ "${2:-}" = "--target" ]; then
    cargo build "${flags[@]}" --target "$triple"
    out="$root/target/$triple/$profile_dir"
  else
    cargo build "${flags[@]}"
    out="$root/target/$profile_dir"
  fi
  for name in "${names[@]}"; do
    cp "$out/$name$ext" "$bin_dir/$name-$triple$ext"
  done
}

mkdir -p "$bin_dir"
if [ "$target" = "universal-apple-darwin" ]; then
  for triple in aarch64-apple-darwin x86_64-apple-darwin; do
    build "$triple" --target
  done
  for name in "${names[@]}"; do
    lipo -create -output "$bin_dir/$name-$target" \
      "$bin_dir/$name-aarch64-apple-darwin" "$bin_dir/$name-x86_64-apple-darwin"
  done
elif [ "$target" = "$host" ]; then
  # No --target: shares target/<profile> with `cargo build` and the tests.
  build "$target"
else
  build "$target" --target
fi

bun run --cwd "$root/apps/extension" build >/dev/null
echo "sidecars ready for $target ($profile)"
