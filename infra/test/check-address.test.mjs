import assert from "node:assert/strict";
import { test } from "node:test";
import { check } from "../check-address.mjs";

const OWN = "198.51.100.20";

/** An install that counts the caller by `counts`, which sees what the caller wrote. */
async function run(counts, given = {}) {
  const said = [], asked = [];
  const get = async (url, headers) => {
    asked.push(url);
    if (url.includes("checkip")) return { status: 200, headers: {}, body: `${OWN}\n` };
    const address = counts(headers["x-forwarded-for"].split(", "), headers);
    return { status: 200, headers: address ? { "x-harbor-counted-as": address === headers["x-harbor-counted-as"] ? "yes" : "no" } : {}, body: "{}" };
  };
  return { code: await check({ host: "demo.example.com", ...given }, { get, say: (t) => said.push(t) }), said, asked };
}

test("the caller's own address is the only good answer", async () => {
  const good = await run(() => OWN);
  assert.equal(good.code, 0);
  assert.match(good.said.at(-1), /^Good/);
  assert.equal(good.said[0], `yes ${OWN}, your own address`);
});

test("a made up address, one for everybody and any other are told apart", async () => {
  for (const [counts, word] of [[(sent) => sent[0], "Bad"], [(sent) => sent.at(-1), "Bad"], [(_, h) => h["x-harbor-address"], "Bad"], [(_, h) => (h["x-harbor-edge-ran"] ? "unknown" : OWN), "Too strict"], [() => "unknown", "Too strict"], [() => "203.0.113.9", "Not clear"]]) {
    const { code, said } = await run(counts);
    assert.equal(code, 1);
    assert.ok(said.at(-1).startsWith(word), said.at(-1));
  }
});

test("a given address is used, and an install that cannot answer is not called good", async () => {
  const { code, asked } = await run(() => "203.0.113.5", { own: "203.0.113.5" });
  assert.equal(code, 0);
  assert.ok(asked.every((url) => url === "https://demo.example.com/v1/health"));
  await assert.rejects(run(() => undefined), /did not answer the question/);
  await assert.rejects(run(() => OWN, { own: "nonsense" }), /--own/);
});
