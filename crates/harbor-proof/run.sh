#!/bin/sh
# Builds the programs, starts a database with a clock that can be moved, and runs the stories.
#   crates/harbor-proof/run.sh [name of a story]
# CARGO, PROOF_TARGET and PROOF_HARBOR can point to another cargo, folder or built Harbor.
# PROOF_PARTS names the files in tests/ to run, all of them without it, and PROOF_LIMIT the seconds
# each may take.
# PROOF_SHOW prints what a story said also when it passed.
# PROOF_SKIP leaves stories out that have these words in their names, for a group that is told in parts.
# PROOF_SHARE=2/3 tells every third story of a file, beginning with the second, for a file that takes too long at once.
# PROOF_BEFORE is a built Harbor from before the update that tests/updated.rs tells of.
# PROOF_PATH=aws runs them through Harbor's functions, with a stand-in for the services of AWS.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cargo=${CARGO:-cargo}
story=${1:-}
parts=${PROOF_PARTS:-functions stories readers months companies waiting changed crossed places parts slow worlds beside last_there companies_beside people links while_asked by_itself by_itself_stopped by_itself_waits by_itself_mended restored letting_go carried left_out settlement stopped one_bill steps billed_again teams updated files file_parts file_prices unbilled programs months_missed settled_days open_again shared_parts dispute_ends disk}
target=${PROOF_TARGET:-$root/target}
mkdir -p "$target"
work=$(mktemp -d "$target/proof.XXXXXX")
name=harbor-proof-$$
begun=
stop() {
  [ -n "$begun" ] || echo "== NOTHING STARTED. This says nothing about any story."
  docker rm -f "$name" > /dev/null 2>&1 || true
  rm -rf "$work"
}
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

# An update begins with the program from before. It knows Stripe only, under one address and with a
# certificate that has to be right, and a Mac trusts no other than those in its keychain. So these
# stories are told on Linux.
# On AWS the functions of that release are told of too, by the part rights.
if [ "${PROOF_PATH:-}" = aws ]; then with=rights; else with=updated; fi
case " $parts " in *" $with "*) updated=yes ;; *) updated= ;; esac
if ! grep -q "$story" "$here/tests/$with.rs"; then updated=; fi
if [ -n "$updated" ] && [ "$(uname)" != Linux ]; then
  echo "The stories of an update are told on Linux only, and are left out here."
  updated=
fi
if [ -n "$updated" ] && [ -z "${PROOF_BEFORE:-}" ]; then
  "$here/before.sh" "$work/before"
  if [ "$with" = rights ]; then set -- --features aws; else set --; fi
  (cd "$work/before" && CARGO_TARGET_DIR="$target/before" "$cargo" build --locked -p harbor-server "$@" --bin harbor)
  PROOF_BEFORE=$target/before/debug/harbor
fi

if [ "$(uname)" = Darwin ]; then
  cc -O2 -Wall -Wextra -Werror -dynamiclib -o "$work/shift" "$here/clock/shift.c"
else
  cc -O2 -Wall -Wextra -Werror -shared -fPIC -o "$work/shift" "$here/clock/shift.c"
fi
mkdir "$work/clock"
head -c 16 /dev/zero > "$work/clock/shift"
chmod 755 "$work" "$work/clock"
chmod 644 "$work/clock/shift"

# The functions only talk to a database that proves who it is. The clock runs years ahead.
(
  cd "$work/clock"
  openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -subj "/CN=proof" -keyout "$work/ca.key" -out ca.pem
  openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout server.key -out "$work/server.csr"
  printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n' > "$work/names"
  openssl x509 -req -in "$work/server.csr" -CA ca.pem -CAkey "$work/ca.key" -CAcreateserial -CAserial "$work/serial" -days 7300 -extfile "$work/names" -out server.crt
  # The stand-in provider answers under the name of the real one.
  openssl req -newkey rsa:2048 -nodes -subj "/CN=api.stripe.com" -keyout "$work/stripe.key" -out "$work/stripe.csr"
  printf 'subjectAltName=DNS:api.stripe.com\nbasicConstraints=CA:FALSE\n' > "$work/names"
  openssl x509 -req -in "$work/stripe.csr" -CA ca.pem -CAkey "$work/ca.key" -CAserial "$work/serial" -days 7300 -extfile "$work/names" -out "$work/stripe.crt"
) 2> "$work/openssl.log" || { cat "$work/openssl.log"; exit 1; }
chmod 644 "$work/clock/server.key"

docker build -q -t harbor-proof-clock "$here/clock" > /dev/null
# A Mac shows a changed file late to a program that has it open there, so the clock is read anew all the time.
follow=
[ "$(uname)" = Linux ] || follow=yes
docker run -d --name "$name" -e PROOF_FOLLOW="$follow" -p 127.0.0.1::5432 -v "$work/clock:/clock:ro" harbor-proof-clock > /dev/null
port=$(docker port "$name" 5432 | head -1 | sed 's/.*://')
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U harbor; do
  tries=$((tries + 1))
  if [ "$tries" -gt 60 ]; then docker logs "$name"; exit 1; fi
  sleep 1
done

export PROOF_HARBOR PROOF_PROVIDER="$target/debug/proof-provider" PROOF_SHIFT="$work/shift" PROOF_CLOCK="$work/clock/shift" PROOF_CA="$work/clock/ca.pem"
export PROOF_BEFORE="${PROOF_BEFORE:-}" PROOF_STRIPE_CERT="$work/stripe.crt" PROOF_STRIPE_KEY="$work/stripe.key"
if [ "${PROOF_PATH:-}" = aws ]; then
  # PROOF_TEMPLATE is the folder of another Harbor, whose template says what its functions may do.
  node "$here/rights.mjs" "${PROOF_TEMPLATE:-$root}" > "$work/rights.json"
  export PROOF_RIGHTS="$work/rights.json"
fi
# Harbor goes on after an error it logs, and so would the story.
export PROOF_ERRORS="$work/errors" PROOF_CAUSED="$work/caused"
: > "$PROOF_ERRORS"
: > "$PROOF_CAUSED"
export PROOF_DATABASE="postgres://harbor:harbor@127.0.0.1:$port"

# Each file is built and run by itself, so that one that does not compile hides no other, and one
# that hangs is ended.
said=
prove() {
  part=$1
  shift
  case " $parts " in *" $part "*) ;; *) return 0 ;; esac
  begun=yes
  echo "== $part"
  # One that does not compile is no story that failed.
  if ! "$cargo" test --locked -p harbor-proof --features stories,beside,people,links,teams,updated --test "$part" --no-run; then
    said="$said $part: DID NOT START."
    return 0
  fi
  names=$story
  if [ -n "${PROOF_SHARE:-}" ]; then
    names=$("$cargo" test --locked -p harbor-proof --features stories,beside,people,links,teams,updated --test "$part" -- --list --format terse "$story" "$@" | sed -n 's/: test$//p' | sort | awk -v share="$PROOF_SHARE" 'BEGIN { split(share, s, "/") } NR % s[2] == s[1] % s[2]')
    if [ -z "$names" ]; then
      said="$said $part: NOTHING IN THIS SHARE."
      return 0
    fi
    set -- --exact
  fi
  # The names are words of their own.
  # shellcheck disable=SC2086
  if ${PROOF_LIMIT:+timeout -k 30 "$PROOF_LIMIT"} "$cargo" test --locked -p harbor-proof --features stories,beside,people,links,teams,updated --test "$part" -- $names ${PROOF_SHOW:+--show-output} "$@"; then
    said="$said $part: passed."
  else
    said="$said $part: FAILED."
  fi
}
if [ "${PROOF_PATH:-}" = aws ]; then
  # The power goes at a statement by way of the relay, and the functions are not behind it. A run
  # does not wait there between two payers, so a card cannot be changed in the middle of it.
  # The way to Stripe leads through a proxy that only a server is told of. Everything in parts goes there.
  # A server of several teams has another way in there, for which there is no stand-in, and the program
  # from before is only told of as a server. Files are in a bucket there and not on a disk. tally.py knows the same names.
  set -- --skip power_was_cut --skip the_preview_did_not_show --skip at_stripe --skip server_is_stopped --skip on_a_disk
  # Nothing waits on its way to a provider where the server asks by itself.
  prove stopped
  prove functions
  prove unread
else
  set --
  if [ "$(uname)" != Linux ]; then
    echo "The stories that go to Stripe are told on Linux only, and are left out here."
    set -- --skip at_stripe
  else
    prove parts
  fi
  prove teams
  # A power cut and two servers at once, which the functions do not have.
  prove carried
fi
if [ -n "$updated" ]; then prove "$with"; fi
for word in ${PROOF_SKIP:-}; do set -- "$@" --skip "$word"; done
prove stories "$@"
prove readers "$@"
prove months "$@"
prove companies "$@"
prove waiting "$@"
prove changed "$@"
prove crossed "$@"
prove places "$@"
prove slow "$@"
prove settlement "$@"
prove files "$@"
prove file_parts "$@"
prove file_prices "$@"
prove written_off "$@"
prove while_asked "$@"
prove refused "$@"
prove disk "$@"
prove dispute_ends "$@"
prove unbilled "$@"
prove months_missed "$@"
prove settled_days "$@"
prove open_again "$@"
prove shared_parts "$@"
prove programs "$@"
prove by_itself "$@"
prove by_itself_stopped "$@"
prove by_itself_waits "$@"
prove by_itself_mended "$@"
prove restored "$@"
prove restored_list "$@"
prove restored_refunds "$@"
prove day_by_hand "$@"
prove provider_knows "$@"
prove unheard "$@"
prove worlds "$@"
prove beside "$@"
prove last_there "$@"
prove companies_beside "$@"
prove people "$@"
prove links "$@"
prove letting_go "$@"
prove left_out "$@"
prove one_bill "$@"
prove steps "$@"
prove billed_again "$@"
# Harbor tries again after two of its transactions waited for each other, so no story fails of it. The database says who they were.
docker logs "$name" 2>&1 | "$here/waits.py"
"$here/errors.py" "$PROOF_ERRORS" "$PROOF_CAUSED" || said="$said errors: FAILED."
echo "==$said"
case "$said" in *FAILED* | *"DID NOT START"* | *NOTHING*) exit 1 ;; '') echo "There is no such part: $parts"; exit 1 ;; esac
