#!/usr/bin/env bash
# Fetches the newest release that is out, checked, so that the next one can be compared with it.
# The folder stays empty when nothing was ever released.
#   infra/releases/last.sh last
set -euo pipefail
out=$1 repo=${GITHUB_REPOSITORY:-CoderHelm/harbor}
mkdir -p "$out"
if ! found=$(gh api "repos/$repo/releases/latest" --jq .tag_name 2>&1); then
  [[ "$found" == *"HTTP 404"* ]] || { echo "$found" >&2; exit 1; }
  echo "There is no release yet."
  exit 0
fi
"$(dirname "$0")/../fetch-release.sh" "$found" "$out"
