#!/usr/bin/env bash
# Builds the Windows release of Offrecord (x64) and collects what goes on
# GitHub Releases in target/release-assets/:
#
#   Offrecord_<version>_x64-setup.exe       the installer (NSIS, for the
#                                           current user, no administrator
#                                           rights); also the update
#   Offrecord_<version>_x64-setup.exe.sig   its updater signature
#
# Usage: scripts/release-windows.sh build <tag>     compile (needs no secrets)
#        scripts/release-windows.sh package <tag>   bundle, sign, check
#        scripts/release-windows.sh all <tag>       both
#
# Runs in Git Bash. ffmpeg.exe and ffprobe.exe are built on Linux or in WSL
# (scripts/build-ffmpeg.sh x86_64-pc-windows-msvc; the release workflow does
# that in a job of its own) and have to be in apps/desktop/src-tauri/binaries/
# already. Environment for `package`:
#
#   TAURI_SIGNING_PRIVATE_KEY     the updater key (contents or path)
#   TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#   SIGNTOOL, ARTIFACT_SIGNING_DLIB, ARTIFACT_SIGNING_METADATA
#                                 optional: code signing with Azure Artifact
#                                 Signing (scripts/sign-windows.ps1, set up
#                                 by the release workflow); without them the
#                                 installer is unsigned and SmartScreen warns
#                                 about an unknown publisher
#   AZURE_TENANT_ID, AZURE_CLIENT_ID, AZURE_CLIENT_SECRET
#                                 the service principal that signs
set -euo pipefail

phase="${1:-}"
tag="${2:-}"
# shellcheck source-path=SCRIPTDIR source=release-common.sh
source "$(dirname "$0")/release-common.sh"
bundle_dir="$root/target/release/bundle"
out="$root/target/release-assets"

case "$phase" in
  build | package | all) ;;
  *) fail "usage: scripts/release-windows.sh build|package|all <tag>" ;;
esac
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) ;;
  *) fail "Windows releases are built on Windows (in Git Bash)." ;;
esac
for tool in jq cargo bun cygpath; do
  command -v "$tool" >/dev/null || fail "$tool is not installed."
done

cd "$root"
version="$(app_version)"
check_tag "$tag" "$version"
updater_pubkey >/dev/null
for name in ffmpeg ffprobe; do
  [[ -f "apps/desktop/src-tauri/binaries/$name-x86_64-pc-windows-msvc.exe" ]] ||
    fail "$name for Windows is missing: run scripts/build-ffmpeg.sh x86_64-pc-windows-msvc on Linux or in WSL."
done

build() {
  # Turns on the updater in this build (src-tauri/src/updates.rs).
  export OFFRECORD_UPDATES=1
  # The helpers are built here, in Git Bash: the build command Tauri runs
  # by itself goes through cmd.exe, where `bash` may be WSL's.
  bash scripts/prepare-sidecars.sh release
  bun run --cwd apps/desktop tauri build --ci --no-bundle \
    "${ffmpeg_config[@]}" --config '{"build":{"beforeBuildCommand":"bun run build"}}'
}

signing() {
  [[ -n "${SIGNTOOL:-}" && -n "${ARTIFACT_SIGNING_DLIB:-}" && -n "${ARTIFACT_SIGNING_METADATA:-}" ]]
}

package() {
  [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] || fail "TAURI_SIGNING_PRIVATE_KEY is not set."
  local config
  config='{"bundle":{"createUpdaterArtifacts":true}}'
  if signing; then
    # The bundler calls this for the helpers, ffmpeg, the app, the uninstaller and
    # the installer, before it signs the update. Forward slashes: the
    # uninstaller's command is quoted with backslashes doubled.
    config="$(jq -cn --arg script "$(cygpath -m "$root/scripts/sign-windows.ps1")" \
      '{bundle: {createUpdaterArtifacts: true, windows: {signCommand: {cmd: "pwsh",
        args: ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", $script, "%1"]}}}}')"
  else
    echo "::warning::No code signing secrets: the Windows installer is unsigned and SmartScreen warns about it."
  fi
  rm -rf "$bundle_dir"
  bun run --cwd apps/desktop tauri bundle --ci --bundles nsis "${ffmpeg_config[@]}" --config "$config"

  local setup="$bundle_dir/nsis/Offrecord_${version}_x64-setup.exe"
  [[ -f "$setup" && -f "$setup.sig" ]] ||
    fail "the bundler did not produce the installer and its signature."

  echo "Checking the release..."
  if signing; then
    local file status
    for file in "$setup" apps/desktop/src-tauri/binaries/*.exe; do
      status="$(pwsh -NoProfile -Command "(Get-AuthenticodeSignature -LiteralPath '$(cygpath -w "$file")').Status")"
      [[ "$status" == "Valid"* ]] || fail "$(basename "$file") is not signed: $status"
    done
  fi
  # The workflow checks every update signature again when it writes
  # latest.json; minisign is not on Windows runners.
  if command -v minisign >/dev/null; then
    verify_update "$setup" "$version"
  fi

  rm -rf "$out"
  mkdir -p "$out"
  cp "$setup" "$setup.sig" "$out/"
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
