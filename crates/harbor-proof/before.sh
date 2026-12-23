#!/bin/sh
# Puts Harbor as it was before the update that the stories in tests/updated.rs tell of into a folder.
#   crates/harbor-proof/before.sh <folder>
# It is the last commit that had only the first database steps, as BEFORE in
# crates/harbor-server/tests/common/shape.rs names them.
set -eu
before=2c3ff881c90198f824d57a0798dfe5588792be63
root=$(cd "$(dirname "$0")/../.." && pwd)
git -C "$root" cat-file -e "$before^{commit}" 2> /dev/null || git -C "$root" fetch -q --depth 1 origin "$before"
mkdir -p "$1"
git -C "$root" archive "$before" | tar -x -C "$1"
