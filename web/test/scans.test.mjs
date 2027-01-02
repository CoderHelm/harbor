import assert from "node:assert/strict";
import { test } from "node:test";
import { wholeScan } from "../src/pages/desk/keys.ts";

test("a scan whose first letters came late is put together again", () => {
  assert.equal(wholeScan("HB1AGRKP5", "1AGRKP5"), "HB1AGRKP5");
  assert.equal(wholeScan("anHB1AGRKP5", "AGRKP5"), "HB1AGRKP5");
  assert.equal(wholeScan("4006381333931", "6381333931"), "4006381333931");
});
test("what was typed before a scan stays out of it", () => {
  assert.equal(wholeScan("anHB1AGRKP5", "HB1AGRKP5"), "HB1AGRKP5");
  assert.equal(wholeScan("ada4006381333931", "4006381333931"), "4006381333931");
  assert.equal(wholeScan("adaLOCK-14", "LOCK-14"), "LOCK-14");
  assert.equal(wholeScan("HB1AGRHB1AGRKP5", "HB1AGRHB1AGRKP5"), "HB1AGRKP5");
});
