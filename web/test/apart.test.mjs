import assert from "node:assert/strict";
import { test } from "node:test";
import { apart } from "../src/pages/billing/apart.ts";

const bill = (on, ...payers) => ({ on, total_minor: payers.reduce((sum, [net, tax]) => sum + net + tax, 0), payers: payers.map(([net]) => ({ lines: [{ net_minor: net }] })) });
const alone = [bill("2027-01-01", [12900, 1097])];

test("a shared bill says when rounding the tax of each part makes a difference", () => {
  assert.equal(apart(alone, bill("2027-01-01", [3225, 274], [9675, 822])), 1);
  assert.equal(apart(alone, bill("2027-02-01", [3225, 275], [9675, 823])), -1);
  assert.equal(apart(alone, bill("2027-01-01", [3225, 274], [9675, 823])), 0);
});

test("it says nothing about another price, a bill that was shared before, or one payer", () => {
  assert.equal(apart(alone, bill("2027-01-01", [3225, 274], [9775, 830])), 0);
  assert.equal(apart([bill("2027-01-01", [3225, 274], [9675, 823])], bill("2027-01-01", [6450, 548], [6450, 548])), 0);
  assert.equal(apart(alone, bill("2027-01-01", [12900, 1096])), 0);
  assert.equal(apart(alone, bill("2026-12-01", [3225, 274], [9675, 822])), 0);
  // The bill that counts is the last one before that day.
  assert.equal(apart([...alone, bill("2027-02-01", [13900, 1182])], bill("2027-03-01", [3225, 274], [9675, 822])), 0);
});
