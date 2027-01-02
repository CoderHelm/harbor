import assert from "node:assert/strict";
import { test } from "node:test";
import { isolated } from "../src/pages/member/isolated.ts";

test("a name that is read from the right is kept in one piece, and no other name changes", () => {
  for (const name of ["דנה לוי", "مخيم (5 أيام)", "Camp דנה"]) assert.equal(isolated(name), `\u2068${name}\u2069`);
  for (const name of ["", "Kai", "Łukasz Żółć", "Γιώργος", "आरव", "$43.00"]) assert.equal(isolated(name), name);
});
