import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import test from "node:test";

// A hook behind a condition is called in one drawing of a page and not in the next, and the page fails.
const behind = /(?:&&|\|\||\?\??)\s*!?\s*\(?\s*(use[A-Z]\w*)\(/g;
const plain = ["useOf"];

test("no hook is called behind a condition", () => {
  const found = globSync("src/**/*.{ts,tsx}").flatMap((file) => [...readFileSync(file, "utf8").matchAll(behind)].filter(([, name]) => !plain.includes(name)).map(([, name]) => `${file}: ${name}`));
  assert.deepEqual(found, []);
});
