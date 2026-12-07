#!/usr/bin/env bash
# Builds the helper binaries the desktop app ships with (native messaging
# host, MCP server) and the browser extension, and puts them where Tauri's
# bundler expects them. Usage: scripts/prepare-sidecars.sh [debug|release]
set -euo pipefail

profile="${1:-release}"
root="$(cd "$(dirname "$0")/.." && pwd)"
triple="$(rustc -vV | sed -n 's/^host: //p')"
bin_dir="$root/apps/desktop/src-tauri/binaries"
ext=""
case "$triple" in *windows*) ext=".exe" ;; esac

cd "$root"
if [ "$profile" = "release" ]; then
  cargo build --release -p offrecord-host -p offrecord-mcp
  out="$root/target/release"
else
  cargo build -p offrecord-host -p offrecord-mcp
  out="$root/target/debug"
fi

mkdir -p "$bin_dir"
for name in offrecord-host offrecord-mcp; do
  cp "$out/$name$ext" "$bin_dir/$name-$triple$ext"
done

bun run --cwd "$root/apps/extension" build >/dev/null
echo "sidecars ready for $triple ($profile)"
