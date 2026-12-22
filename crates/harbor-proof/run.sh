#!/bin/sh
# Builds the programs, starts a database with a clock that can be moved, and runs the stories.
#   crates/harbor-proof/run.sh [name of a story]
# CARGO, PROOF_TARGET and PROOF_HARBOR can point to another cargo, folder or built Harbor, and
# PROOF_FEATURES=stories leaves out the stories with the old system.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cargo=${CARGO:-cargo}
story=${1:-}
features=${PROOF_FEATURES:-stories,beside}
target=${PROOF_TARGET:-$root/target}
mkdir -p "$target"
work=$(mktemp -d "$target/proof.XXXXXX")
name=harbor-proof-$$
stop() { docker rm -f "$name" > /dev/null 2>&1 || true; rm -rf "$work"; }
trap stop EXIT
trap 'exit 130' INT TERM

"$cargo" build --locked -p harbor-proof --bin proof-provider
if [ -z "${PROOF_HARBOR:-}" ]; then
  "$cargo" build --locked -p harbor-server --bin harbor
  PROOF_HARBOR=$target/debug/harbor
fi

if [ "$(uname)" = Darwin ]; then
  cc -O2 -Wall -Wextra -Werror -dynamiclib -o "$work/shift" "$here/clock/shift.c"
else
  cc -O2 -Wall -Wextra -Werror -shared -fPIC -o "$work/shift" "$here/clock/shift.c"
fi
mkdir "$work/clock"
head -c 8 /dev/zero > "$work/clock/shift"
chmod 755 "$work" "$work/clock"
chmod 644 "$work/clock/shift"

docker build -q -t harbor-proof-clock "$here/clock" > /dev/null
docker run -d --name "$name" -p 127.0.0.1::5432 -v "$work/clock:/clock:ro" harbor-proof-clock > /dev/null
port=$(docker port "$name" 5432 | head -1 | sed 's/.*://')
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U harbor; do
  tries=$((tries + 1))
  if [ "$tries" -gt 60 ]; then docker logs "$name"; exit 1; fi
  sleep 1
done

export PROOF_HARBOR PROOF_PROVIDER="$target/debug/proof-provider" PROOF_SHIFT="$work/shift" PROOF_CLOCK="$work/clock/shift"
export PROOF_DATABASE="postgres://harbor:harbor@127.0.0.1:$port"

# Each file is built and run by itself, so that one that does not compile hides no other.
said=
prove() {
  part=$1
  shift
  echo "== $part"
  if "$cargo" test --locked -p harbor-proof --features "$features" "$@"; then said="$said $part: passed."; else said="$said $part: FAILED."; fi
}
prove "the proof itself" --lib -- "$story"
case ",$features," in
  *,stories,*)
    prove stories --test stories -- "$story"
    prove readers --test readers -- "$story"
    prove worlds --test worlds -- "$story"
    ;;
esac
case ",$features," in *,beside,*) prove beside --test beside -- "$story" ;; esac
echo "==$said"
case "$said" in *FAILED*) exit 1 ;; esac
