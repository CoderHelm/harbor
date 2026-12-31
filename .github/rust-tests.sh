#!/usr/bin/env bash
# One part of the Rust tests: rust-tests.sh <part> <parts>. All parts together run every one of them.
set -uo pipefail
part=$1 parts=$2

# About how many seconds each of the long ones takes. A file that is not named here counts as 30.
# When one part takes much longer than the others, bring these up to date from the times in its log.
seconds="by_itself 450 billing_run 440 hosted 430 moves 400 teams 400 payment_questions 330 moving_payments 240 who_owes 230 member_lists 220 roles 220
rules 220 billed_again 190 billing_money 180 charged_after_credit 180 pay_links 180 billing_corrections 150 demo_cards 140 payment_fails 130
developers 120 late_answers 120 memberships 110 desk 100 one_card 100 payment_twice 90 run_goes_on 90 shares 90 written_off 90 booking_fees 80
coach_away 80 club_day 70 schedule 70 bookings 60 refused_connection 60 reports 60 content 50 joining_fee 50 payment_taken_back 50 regions 50
what_it_costs 50"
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
