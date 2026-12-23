#!/bin/sh
# Builds the programs, starts a database with a clock that can be moved, and runs the stories.
#   crates/harbor-proof/run.sh [name of a story]
# CARGO, PROOF_TARGET and PROOF_HARBOR can point to another cargo, folder or built Harbor.
# PROOF_PARTS names the files in tests/ to run, all of them without it, and PROOF_LIMIT the seconds
# each may take.
# PROOF_PATH=aws runs them through Harbor's functions, with a stand-in for the services of AWS.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cargo=${CARGO:-cargo}
story=${1:-}
parts=${PROOF_PARTS:-functions stories readers months companies waiting worlds beside companies_beside people links letting_go left_out one_bill steps teams}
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

# Each file is built and run by itself, so that one that does not compile hides no other, and one
# that hangs is ended.
said=
prove() {
  part=$1
  shift
  case " $parts " in *" $part "*) ;; *) return 0 ;; esac
  echo "== $part"
  if ${PROOF_LIMIT:+timeout -k 30 "$PROOF_LIMIT"} "$cargo" test --locked -p harbor-proof --features stories,beside,people,links,teams --test "$part" -- "$story" "$@"; then
    said="$said $part: passed."
  else
    said="$said $part: FAILED."
  fi
}
if [ "${PROOF_PATH:-}" = aws ]; then
  # The power goes at a statement by way of the relay, and the functions are not behind it. A run
  # does not wait there between two payers, so a card cannot be changed in the middle of it.
  # A server of several teams has another way in there, for which there is no stand-in. tally.py knows
  # the same names.
  set -- --skip power_was_cut --skip the_preview_did_not_show
  prove functions
else
  set --
  prove teams
fi
prove stories "$@"
prove readers "$@"
prove months "$@"
prove companies "$@"
prove waiting "$@"
prove worlds "$@"
prove beside "$@"
prove companies_beside "$@"
prove people "$@"
prove links "$@"
prove letting_go "$@"
prove left_out "$@"
prove one_bill "$@"
prove steps "$@"
echo "==$said"
case "$said" in *FAILED*) exit 1 ;; '') echo "There is no such part: $parts"; exit 1 ;; esac
