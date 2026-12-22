#!/bin/sh
# Builds the programs, starts a database with a clock that can be moved, and runs the stories.
#   crates/harbor-proof/run.sh [name of a story]
# CARGO, PROOF_TARGET and PROOF_HARBOR can point to another cargo, folder or built Harbor, and
# PROOF_FEATURES=stories leaves out the stories with the old system. With `people` in it there are
# also those of somebody who signs in.
# PROOF_PATH=aws runs them through Harbor's functions, with a stand-in for the services of AWS.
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
  if [ "${PROOF_PATH:-}" = aws ]; then
    "$cargo" build --locked -p harbor-server --features aws --bin harbor
  else
    "$cargo" build --locked -p harbor-server --bin harbor
  fi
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

# The functions only talk to a database that proves who it is. The clock runs years ahead.
(
  cd "$work/clock"
  openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -subj "/CN=proof" -keyout "$work/ca.key" -out ca.pem
  openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout server.key -out "$work/server.csr"
  printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n' > "$work/names"
  openssl x509 -req -in "$work/server.csr" -CA ca.pem -CAkey "$work/ca.key" -CAcreateserial -CAserial "$work/serial" -days 7300 -extfile "$work/names" -out server.crt
) 2> "$work/openssl.log" || { cat "$work/openssl.log"; exit 1; }
chmod 644 "$work/clock/server.key"

docker build -q -t harbor-proof-clock "$here/clock" > /dev/null
docker run -d --name "$name" -p 127.0.0.1::5432 -v "$work/clock:/clock:ro" harbor-proof-clock > /dev/null
port=$(docker port "$name" 5432 | head -1 | sed 's/.*://')
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U harbor; do
  tries=$((tries + 1))
  if [ "$tries" -gt 60 ]; then docker logs "$name"; exit 1; fi
  sleep 1
done

export PROOF_HARBOR PROOF_PROVIDER="$target/debug/proof-provider" PROOF_SHIFT="$work/shift" PROOF_CLOCK="$work/clock/shift" PROOF_CA="$work/clock/ca.pem"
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
    # The power goes at a statement by way of the relay, and the functions are not behind it.
    if [ "${PROOF_PATH:-}" = aws ]; then
      prove functions --test functions -- "$story"
      # A run does not wait there between two payers, so a card cannot be changed in the middle of it.
      prove stories --test stories -- "$story" --skip power_was_cut --skip the_preview_did_not_show
    else
      prove stories --test stories -- "$story"
    fi
    prove readers --test readers -- "$story"
    prove months --test months -- "$story"
    prove companies --test companies -- "$story" ${PROOF_PATH:+--skip power_was_cut}
    prove waiting --test waiting -- "$story"
    prove worlds --test worlds -- "$story"
    ;;
esac
case ",$features," in
  *,beside,*)
    prove beside --test beside -- "$story" ${PROOF_PATH:+--skip power_was_cut}
    prove "companies beside" --test companies_beside -- "$story"
    ;;
esac
case ",$features," in
  *,people,*)
    # The functions let people in through the company's directory, which has no stand-in here.
    if [ "${PROOF_PATH:-}" = aws ]; then
      echo "== people: not on this path, nobody can sign in by link there"
    else
      prove people --test people -- "$story"
    fi
    ;;
esac
echo "==$said"
case "$said" in *FAILED*) exit 1 ;; esac
