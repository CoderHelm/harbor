import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

/** How many copies of the demo each story opens. A new story opens none: it goes into one of these files and uses the copy that is open there. */
const OPENS = { "demo.spec.ts": 3, "demo-member.spec.ts": 1 };

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
/** A browser context that begins without the cookie of another one is a new visitor, and gets a copy of its own. */
const copies = (code) => [...code.matchAll(/\bnewContext\(([^;]*)\);/g)].filter(([, how]) => !how.includes("storageState")).length;

test("all stories together open no more copies of the demo than one address may", () => {
  const limit = Number(/from_one_address: (\d+)/.exec(read("../../crates/harbor-server/src/hosted/mod.rs"))?.[1]);
  assert.ok(limit > 0, "the limit is not where it was, in crates/harbor-server/src/hosted/mod.rs");
  const all = readdirSync(new URL("../e2e", import.meta.url), { recursive: true }).filter((f) => f.endsWith(".ts")).map((f) => [f, read(`../e2e/${f}`)]);
  const demo = all.filter(([, code]) => /HARBOR_DEMO_URL|:4617|\/v1\/demo["?]/.test(code));
  const why = `One address may hold ${limit} copies of the demo for hours, and every story runs from one address. Put the story into demo-member.spec.ts or demo.spec.ts, on a page of the copy that is open there.`;
  assert.deepEqual(Object.fromEntries(demo.map(([f, code]) => [f, copies(code)])), OPENS, why);
  const opened = Object.values(OPENS).reduce((sum, n) => sum + n, 0);
  assert.ok(opened <= limit, `The stories open ${opened} copies. ${why}`);
  // A page that the test is given has a context of its own, which is not counted above.
  for (const [f, code] of demo) assert.doesNotMatch(code, /async \(\{[^}]*\b(page|context|request)\b[^}]*\}/, `${f}: open no page besides the ones of its context. ${why}`);
});
