#!/usr/bin/env bash
# One part of the Rust tests: rust-tests.sh <part> <parts>. All parts together run every one of them.
set -uo pipefail
part=$1 parts=$2

# The longest first, so that each part takes about as long as the others. A file that is not named here comes after them.
long="member_lists updating bookings moving_payments hosted who_owes roles billing_run demo_cards moves billing_money pay_links payment_fails payment_twice schedule payment_questions content"
known=$(cargo metadata --locked --no-deps --format-version 1 | jq -r '.packages[].targets[] | select(.kind == ["test"]) | .name' | sort -u) || exit 1
[ -n "$known" ] || { echo "no test files found"; exit 1; }
files=$({ for name in $long; do grep -x "$name" <<< "$known"; done; echo "$known"; } | awk '!seen[$0]++')

# Dealt out like cards, there and back, so that no part gets the longest of every round.
mine=()
at=0
for name in $files; do
  round=$((at / parts)) place=$((at % parts))
  [ $((round % 2)) = 1 ] && place=$((parts - 1 - place))
  [ "$place" = $((part - 1)) ] && mine+=(--test "$name")
  at=$((at + 1))
done
echo "part $part of $parts: ${mine[*]}"
[ "${RUST_TESTS_LIST:-}" ] && exit

failed=0
[ "${#mine[@]}" = 0 ] || cargo test --locked --features aws --no-fail-fast "${mine[@]}" || failed=1
if [ "$part" = "$parts" ]; then
  cargo test --locked --features aws --no-fail-fast --lib --bins || failed=1
  cargo test --locked --features aws --no-fail-fast --doc || failed=1
fi
exit "$failed"
