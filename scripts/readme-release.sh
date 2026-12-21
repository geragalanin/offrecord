#!/usr/bin/env bash
# Points the README at a published release: the download links at the top and
# under Install, and every other place that names the version.
#
# Usage: scripts/readme-release.sh [version]    (default: the newest release)
#
# Run it right after publishing a release (docs/development.md, "Cutting a
# release"). It changes README.md only when every file it links to can be
# downloaded, so the page never offers a file that isn't there.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readme="$root/README.md"
repo="geragalanin/offrecord"

fail() {
  echo "error: $*" >&2
  exit 1
}

version="${1:-}"
if [[ -z "$version" ]]; then
  # Pre-releases count, drafts don't: GitHub lists those only to maintainers.
  version="$(curl -fsSL "https://api.github.com/repos/$repo/releases?per_page=1" |
    jq -r '.[0].tag_name // ""')"
  [[ -n "$version" ]] || fail "GitHub lists no published release."
fi
version="${version#v}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || fail "$version is not a version."

# What the README names now: all of its download links must agree.
current="$( (grep -oE "$repo/releases/download/v[^/]+/" "$readme" || true) | sort -u | sed -E 's|.*/v([^/]+)/|\1|')"
[[ -n "$current" ]] || fail "README.md has no download links."
[[ "$current" != *$'\n'* ]] || fail "README.md links to several versions: ${current//$'\n'/, }."

new="$(mktemp)"
trap 'rm -f "$new"' EXIT
# Whole versions only: 0.2.0 is not a part of 10.2.0, 0.2.0-rc.1 or 0.2.0.1.
CURRENT="$current" VERSION="$version" \
  perl -pe 's/(?<![0-9.])\Q$ENV{CURRENT}\E(?![0-9-]|\.[0-9])/$ENV{VERSION}/g' "$readme" >"$new"

while read -r url; do
  curl -fsSLI -o /dev/null "$url" || fail "$url can't be downloaded. Is the release published?"
  echo "ok  ${url##*/}"
done < <(grep -oE "https://github.com/$repo/releases/download/[^\")]+" "$new" | sort -u)

if cmp -s "$new" "$readme"; then
  echo "README.md is at $version already."
else
  cat "$new" >"$readme"
  echo "README.md: $current -> $version"
fi
if [[ "$version" != *-* ]] && grep -q "an early release" "$readme"; then
  echo "This is a full release: reword \"an early release\" and the answer about updates."
fi
