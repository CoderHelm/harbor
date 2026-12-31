#!/usr/bin/env bash
# One part of the Rust tests: rust-tests.sh <part> <parts>. All parts together run every one of them.
set -uo pipefail
part=$1 parts=$2

# About how many seconds each of the long ones takes. A file that is not named here counts as 30.
# When one part takes much longer than the others, bring these up to date from the times in its log.
seconds="teams 450 hosted 400 roles 360 who_owes 340 billing_run 290 payment_questions 260 moving_payments 250 member_lists 220 moves 190 by_itself 190
billing_corrections 160 billing_money 160 demo_cards 150 developers 150 payment_fails 140 pay_links 130 regions 120 coach_away 100 one_card 100
bookings 90 staff_directory 80 schedule 80 payment_twice 80 content 80 billed_again 80 memberships 70 reports 70 booking_fees 70 desk 60 club_day 60
refused_connection 60 guarded 60 run_goes_on 60 updating 60 lists 50 written_off 50"
known=$(cargo metadata --locked --no-deps --format-version 1 | jq -r '.packages[].targets[] | select(.kind == ["test"]) | .name' | sort -u) || exit 1
[ -n "$known" ] || { echo "no test files found"; exit 1; }

# The longest first, each to the part that has the least so far. The last part also builds and runs what is not a file of tests.
mine=()
while read -r name; do mine+=(--test "$name"); done < <(
  awk 'NR == FNR { for (i = 1; i < NF; i += 2) takes[$i] = $(i + 1); next } { print (($1 in takes) ? takes[$1] : 30), $1 }' <(echo "$seconds") <(echo "$known") |
    sort -k1,1nr -k2 |
    awk -v parts="$parts" -v part="$part" 'BEGIN { has[parts] = 360 }
      { to = 1; for (p = 2; p <= parts; p++) if (has[p] + 0 < has[to] + 0) to = p; has[to] += $1; if (to == part) print $2 }'
)
echo "part $part of $parts: ${mine[*]}"
[ "${RUST_TESTS_LIST:-}" ] && exit

failed=0
[ "${#mine[@]}" = 0 ] || cargo test --locked --features aws --no-fail-fast "${mine[@]}" || failed=1
if [ "$part" = "$parts" ]; then
  cargo test --locked --features aws --no-fail-fast --lib --bins || failed=1
  cargo test --locked --features aws --no-fail-fast --doc || failed=1
fi
exit "$failed"
