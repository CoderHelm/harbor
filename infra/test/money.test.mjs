/**
 * Every request that can write down a payment, and whether it asks first if the database was put back to an earlier state. A new
 * way of taking money is not in this list, and is found here.
 *
 * Staff who take money for what somebody owes are warned: call `put_back::warn`, and write `WARNED`. Anything else needs a reason.
 */
import assert from "node:assert/strict";
import { test } from "node:test";
import { functions, reached } from "./calls.mjs";

const WARNED = "";
const WAYS = {
  "billing/debts.rs charge": WARNED,
  "billing/failures.rs decide": WARNED,
  "billing/payments.rs take": WARNED,
  "billing/terminals.rs pay": WARNED,
  "sales.rs charge": WARNED,
  "sales.rs take_payment": WARNED,
  // A member is not warned. Nothing is taken from them until somebody resumes.
  "hosted/member/bills.rs pay": "begin_charge holds it",
  "moving_payments/links.rs open": "pay_links::begin holds it",
  "billing/accounts.rs sell_gift_card": "sells something new",
  "billing/matching.rs whose": "the money is at the bank already",
  // These only write down what a provider says about a payment that was asked for before.
  "billing/accounts.rs store": "hears about earlier ones", "billing/accounts.rs pretend": "hears about earlier ones", "billing/accounts.rs use_gift_card": "hears about earlier ones",
  "billing/pay_links.rs let_go": "hears about earlier ones", "billing/pay_links.rs pretend": "hears about earlier ones", "billing/payments.rs ask_again": "hears about earlier ones",
  "billing/payments.rs refund": "hears about earlier ones", "billing/shared_payouts.rs give_to": "hears about earlier ones", "billing/terminals.rs cancel": "hears about earlier ones",
  "moving_payments/links.rs back": "hears about earlier ones", "moving_payments/proving.rs works": "hears about earlier ones",
  "moving_payments/history.rs take_on": "takes on what another system was paid",
};

test("every request that can write down a payment looks first whether the database was put back, or says why not", () => {
  const all = functions((file) => !/^(demo|billing\/demo|hosted\/teams)/.test(file)), ways = {};
  for (const [place, { asked }] of Object.entries(all)) {
    if (!asked || asked === "get") continue;
    const way = reached(all, [place]);
    if (Object.keys(way).some((p) => all[p].body.includes("INSERT INTO billing.payment ("))) ways[place] = "billing/put_back.rs warn" in way;
  }
  assert.deepEqual(Object.keys(ways).sort(), Object.keys(WAYS).sort());
  assert.deepEqual(Object.keys(ways).filter((place) => ways[place] !== (WAYS[place] === WARNED)), []);
});
