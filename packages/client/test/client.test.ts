import assert from "node:assert/strict";
import { createHash, createHmac, verify, webcrypto } from "node:crypto";
import { test } from "node:test";
import { type DeviceKey, HarborError, ask, createHarbor, createHarborServer, memory } from "../src/index.ts";
import { verifyWebhook } from "../src/webhooks.ts";

const url = "https://harbor.example.com";
const redirect = "https://www.example.com/account";
type Seen = { method: string; path: string; headers: Headers; body: string };

/** Answers in turn, and remembers what was asked. */
function fake(...answers: ((seen: Seen) => Response | Promise<Response>)[]) {
  const seen: Seen[] = [];
  const fetch = async (to: Request | URL | string, init?: RequestInit) => {
    const r = to instanceof Request ? to : new Request(to, init);
    const at = { method: r.method, path: new URL(r.url).pathname, headers: r.headers, body: await r.text() };
    seen.push(at);
    const answer = answers[Math.min(seen.length, answers.length) - 1];
    if (!answer) throw new Error("nothing to answer");
    return answer(at);
  };
  return { seen, fetch: fetch as typeof globalThis.fetch };
}
const json = (body: unknown, status = 200, headers = {}) => () => Response.json(body, { status, headers });
const gone = () => Promise.reject(new TypeError("fetch failed"));
const tokens = (n: number) => json({ access_token: `a${n}`, refresh_token: `r${n}`, expires_in: 600, scope: "profile bookings", token_type: "Bearer" });
const retry = { longest: 5 };

test("the key goes to public routes, and a member's token only to their own", async () => {
  const { seen, fetch } = fake(json([]), json({}));
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a1", refresh: "r1", until: Date.now() + 1e6, scopes: ["profile"], visit: "v" }));
  const harbor = createHarbor({ url: `${url}/`, key: "hbp_x", fetch, store, device: false });
  await ask(harbor.api.GET("/v1/public/clubs"));
  await ask(harbor.api.GET("/v1/me"));
  assert.equal(seen[0]?.headers.get("x-harbor-key"), "hbp_x");
  assert.equal(seen[0]?.headers.get("authorization"), null);
  assert.equal(seen[1]?.headers.get("authorization"), "Bearer a1");
});

test("a change is sent again with the same key, and a plain no is not", async () => {
  const { seen, fetch } = fake(gone, json({}, 503), json({ id: "b1" }, 201));
  const server = createHarborServer({ url, secretKey: "hbk_x", fetch, retry });
  await ask(server.api.POST("/v1/people", { body: { first_name: "Ada", last_name: "Moss" } }));
  const keys = seen.map((s) => s.headers.get("idempotency-key"));
  assert.equal(seen.length, 3);
  assert.ok(keys[0] && keys.every((k) => k === keys[0]));
  assert.ok(seen.every((s) => s.body.includes("Ada") && s.headers.get("x-api-key") === "hbk_x"));

  const no = fake(json({ type: "invalid", status: 422, detail: "Write a name.", field: "first_name" }, 422));
  const other = createHarborServer({ url, secretKey: "hbk_x", fetch: no.fetch, retry });
  await assert.rejects(ask(other.api.POST("/v1/people", { body: { first_name: "", last_name: "" } })), (e: HarborError) => {
    assert.deepEqual([e.type, e.status, e.field, e.message], ["invalid", 422, "first_name", "Write a name."]);
    return true;
  });
  assert.equal(no.seen.length, 1);
});

test("it says when nothing answers, and does not wait longer than a person would", async () => {
  const off = fake(gone);
  const a = createHarbor({ url, key: "hbp_x", fetch: off.fetch, retry, store: memory() });
  await assert.rejects(ask(a.api.GET("/v1/public/clubs")), { type: "offline", status: 0 });
  assert.equal(off.seen.length, 3);
  const busy = fake(json({ type: "too_many", status: 429, detail: "Too many requests." }, 429, { "retry-after": "50" }));
  const b = createHarbor({ url, key: "hbp_x", fetch: busy.fetch, retry, store: memory() });
  await assert.rejects(ask(b.api.GET("/v1/public/clubs")), { type: "too_many", retryAfter: 50 });
  assert.equal(busy.seen.length, 1);
});

test("signing in uses PKCE, answers only its own question, and works once", async () => {
  const { seen, fetch } = fake(tokens(1), json({ first_name: "Ada" }));
  const store = memory();
  // Node has no sessionStorage of its own to lean on.
  Object.defineProperty(globalThis, "sessionStorage", { value: memory(), configurable: true });
  const harbor = createHarbor({ url, key: "hbp_x", redirect, scopes: ["profile"], fetch, store, device: false });
  const to = new URL(await harbor.signIn.address({ from: "https://www.example.com/schedule" }));
  const ask1 = Object.fromEntries(to.searchParams);
  assert.deepEqual([to.pathname, ask1.client_id, ask1.redirect_uri, ask1.code_challenge_method, ask1.scope], ["/v1/oauth/authorize", "hbp_x", redirect, "S256", "profile"]);

  assert.equal(await harbor.signIn.finish(redirect), null);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c&state=somebody-elses`), null);
  assert.equal(seen.length, 0);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c1&iss=${url}&state=${ask1.state}`), "https://www.example.com/schedule");
  const sent = Object.fromEntries(new URLSearchParams(seen[0]?.body));
  assert.equal(createHash("sha256").update(sent.code_verifier ?? "").digest("base64url"), ask1.code_challenge);
  assert.deepEqual([sent.code, sent.redirect_uri], ["c1", redirect]);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c1&state=${ask1.state}`), null);
  await ask(harbor.api.GET("/v1/me"));
  assert.equal(seen[1]?.headers.get("authorization"), "Bearer a1");

  const next = new URL(await harbor.signIn.address());
  await assert.rejects(harbor.signIn.finish(`${redirect}?error=invalid_scope&error_description=No.&iss=${url}&state=${next.searchParams.get("state")}`), { type: "invalid_scope", detail: "No." });
});

test("many requests at once refresh once, and a refused refresh signs out", async () => {
  const store = memory();
  const old = JSON.stringify({ access: "a0", refresh: "r0", until: 0, scopes: ["profile"], visit: "v" });
  store.setItem("harbor.hbp_x", old);
  const { seen, fetch } = fake(tokens(1), json({}));
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device: false });
  await Promise.all([1, 2, 3].map(() => ask(harbor.api.GET("/v1/me"))));
  assert.equal(seen.filter((s) => s.path === "/v1/oauth/token").length, 1);
  assert.equal(harbor.signIn.visit, "v");

  store.setItem("harbor.hbp_x", old);
  let told = 0;
  const no = createHarbor({ url, key: "hbp_x", fetch: fake(json({ type: "invalid_grant" }, 400)).fetch, store, device: false });
  no.signIn.watch(() => told++);
  await assert.rejects(ask(no.api.GET("/v1/me")), { type: "signed_out" });
  assert.deepEqual([no.signIn.signedIn, told], [false, 1]);

  // A dropped network is not a sign-out, and the refresh token is not sent twice.
  store.setItem("harbor.hbp_x", old);
  const off = fake(gone);
  const dropped = createHarbor({ url, key: "hbp_x", fetch: off.fetch, store, retry, device: false });
  await assert.rejects(ask(dropped.api.GET("/v1/me")), { type: "offline" });
  assert.deepEqual([dropped.signIn.signedIn, off.seen.length], [true, 1]);
});

test("a token that was refused is replaced once, with the same key for the change", async () => {
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: Date.now() + 1e6, scopes: ["bookings"], visit: "v" }));
  const { seen, fetch } = fake(json({ type: "signed_out" }, 401), tokens(1), json({ id: "b1" }, 201));
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device: false });
  await ask(harbor.api.POST("/v1/me/bookings", { body: { class_id: "c1" } }));
  assert.deepEqual(seen.map((s) => s.headers.get("authorization")), ["Bearer a0", null, "Bearer a1"]);
  assert.equal(seen[0]?.headers.get("idempotency-key"), seen[2]?.headers.get("idempotency-key"));
  assert.equal(seen[2]?.body, seen[0]?.body);
});

async function phone() {
  const pair = await webcrypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]);
  const { x = "", y = "" } = await webcrypto.subtle.exportKey("jwk", pair.publicKey);
  const key: DeviceKey = {
    point: async () => ({ x, y }),
    sign: async (of) => new Uint8Array(await webcrypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, of)),
  };
  return key;
}
const part = (token: string | null | undefined, n: number) => JSON.parse(Buffer.from(token?.split(".")[n] ?? "", "base64url").toString());

test("tokens are tied to the phone, and every try has a proof of its own", async () => {
  const tied = (n: number) => json({ access_token: `a${n}`, refresh_token: `r${n}`, expires_in: 600, scope: "profile", token_type: "DPoP" });
  const nonce = { "dpop-nonce": "n1", "www-authenticate": 'DPoP algs="ES256", error="use_dpop_nonce"' };
  const { seen, fetch } = fake(json({ error: "use_dpop_nonce" }, 400, nonce), tied(1), json({}, 401, nonce), json({}, 503), json({}), tied(2), json({}));
  const [device, kept] = [await phone(), memory()];
  // A phone's secure storage answers later, and its browser gives the address back.
  const store = { getItem: async (k: string) => kept.getItem(k), setItem: async (k: string, v: string) => void kept.setItem(k, v), removeItem: async (k: string) => void kept.removeItem(k) };
  let opened = new URL(url);
  const open = async (address: string, to: string) => {
    opened = new URL(address);
    return `${to}?code=c1&iss=${encodeURIComponent(url)}&state=${opened.searchParams.get("state")}`;
  };
  const options = { url, key: "hbp_x", redirect: "com.example.app:/account", fetch, store, device, open, retry };
  const harbor = createHarbor(options);
  await harbor.signIn.ready();
  assert.equal(harbor.signIn.signedIn, false);
  assert.equal(await harbor.signIn.device(), null);
  assert.equal(await harbor.signIn.start(), true);
  assert.equal(await harbor.signIn.device(), device);
  const { x, y } = await device.point();
  assert.equal(opened.searchParams.get("dpop_jkt"), createHash("sha256").update(`{"crv":"P-256","kty":"EC","x":"${x}","y":"${y}"}`).digest("base64url"));
  await ask(harbor.api.GET("/v1/me"));
  const proofs = seen.map((s) => s.headers.get("dpop"));
  assert.equal(seen.length, 5);
  assert.equal(new Set(proofs.map((p) => part(p, 1).jti)).size, 5);
  assert.deepEqual(proofs.map((p) => part(p, 1).nonce), [undefined, "n1", "n1", "n1", "n1"]);
  const last = part(proofs[4], 1);
  assert.deepEqual([last.htm, last.htu, last.ath], ["GET", `${url}/v1/me`, createHash("sha256").update("a1").digest("base64url")]);
  assert.deepEqual([part(proofs[4], 0).typ, seen[4]?.headers.get("authorization")], ["dpop+jwt", "DPoP a1"]);
  const [text, mark] = [proofs[4]?.split(".").slice(0, 2).join("."), Buffer.from(proofs[4]?.split(".")[2] ?? "", "base64url")];
  assert.ok(verify("sha256", Buffer.from(text ?? ""), { key: { kty: "EC", crv: "P-256", x, y }, format: "jwk", dsaEncoding: "ieee-p1363" }, mark));

  // Opened again: signed in once the store has answered.
  const later = createHarbor(options);
  assert.equal(later.signIn.signedIn, false);
  await later.signIn.ready();
  assert.equal(later.signIn.signedIn, true);
  assert.equal(await later.signIn.token("a1"), "a2");
  assert.ok(part(seen[5]?.headers.get("dpop"), 1).jti);

  // Closing the browser is not an error, and an answer from another Harbor is.
  assert.equal(await createHarbor({ ...options, open: async () => null }).signIn.start(), false);
  const other = async (address: string, to: string) => `${to}?code=c&iss=https://other.example.com&state=${new URL(address).searchParams.get("state")}`;
  await assert.rejects(createHarbor({ ...options, open: other }).signIn.start(), { type: "wrong_issuer" });
});

test("an answer that does not say which Harbor it is from is not used", async () => {
  const open = async (address: string, to: string) => `${to}?code=c&state=${new URL(address).searchParams.get("state")}`;
  for (const about of [json({ issuer: url }), json({}, 404), gone]) {
    const { seen, fetch } = fake(about, tokens(1));
    await assert.rejects(createHarbor({ url, key: "hbp_x", redirect, store: memory(), device: await phone(), open, fetch }).signIn.start(), { type: "wrong_issuer" });
    assert.equal(seen.filter((s) => s.path === "/v1/oauth/token").length, 0);
  }
});

test("nobody gets tokens that are tied to nothing unless the app asks for them", async () => {
  const nameless = json({ type: "address_needed" }, 404);
  const good = async (address: string, to: string) => `${to}?code=c&iss=${url}&state=${new URL(address).searchParams.get("state")}`;
  // What a Harbor without an address answers, before the member has typed anything.
  const refused = async (address: string, to: string) => `${to}?error=address_needed&error_description=No.&state=${new URL(address).searchParams.get("state")}`;
  const options = { url, key: "hbp_x", redirect };
  for (const [open, device, answers, type, asked] of [
    [refused, await phone(), [nameless, tokens(1)], "address_needed", 0],
    [good, await phone(), [json({ type: "address_needed", error: "address_needed" }, 400), tokens(1)], "address_needed", 1],
    [good, await phone(), [tokens(1)], "not_tied", 1],
    // Node keeps no key, like a browser without a place for one. The member is not sent away first.
    [good, undefined, [tokens(1)], "no_key", 0],
  ] as const) {
    const [store, { seen, fetch }] = [memory(), fake(...answers)];
    await assert.rejects(createHarbor({ ...options, open, device, store, fetch }).signIn.start(), { type });
    assert.equal(store.getItem("harbor.hbp_x"), null);
    assert.equal(seen.filter((s) => s.path === "/v1/oauth/token").length, asked, type);
  }
  // Said in so many words, it works, also without an address.
  const open = async (address: string, to: string) => `${to}?code=c&state=${new URL(address).searchParams.get("state")}`;
  const [store, { seen, fetch }] = [memory(), fake(nameless, tokens(1), json({}))];
  const plain = createHarbor({ ...options, open, device: false, store, fetch });
  assert.equal(await plain.signIn.start(), true);
  await ask(plain.api.GET("/v1/me"));
  assert.deepEqual(seen.map((s) => [s.headers.has("dpop"), s.headers.get("authorization")]), [[false, null], [false, null], [false, "Bearer a1"]]);
  // And what is kept from then is no sign-in for an app that wants them tied.
  assert.equal(createHarbor({ ...options, open, device: await phone(), store, fetch }).signIn.signedIn, false);
});

test("signing out ends it here even when the network is gone", async () => {
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: Date.now() + 1e6, scopes: [], visit: "v" }));
  const harbor = createHarbor({ url, key: "hbp_x", fetch: fake(gone).fetch, store, device: false });
  await harbor.signIn.signOut();
  assert.equal(harbor.signIn.signedIn, false);
});

test("a secret key stays out of pages, and Harbor is reached over https", () => {
  assert.throws(() => createHarbor({ url, key: "hbk_secret" }), { type: "wrong_key" });
  assert.throws(() => createHarbor({ url: "http://harbor.example.com", key: "hbp_x" }), { type: "not_https" });
  assert.ok(createHarbor({ url: "http://127.0.0.1:4619", key: "hbp_x" }));
  Object.assign(globalThis, { window: { document: {} } });
  try {
    assert.throws(() => createHarborServer({ url, secretKey: "hbk_x" }), { type: "secret_in_browser" });
  } finally {
    Reflect.deleteProperty(globalThis, "window");
  }
});

test("a webhook is checked as Harbor signs it", async () => {
  const body = JSON.stringify({ id: "e1", type: "booking.made" });
  const now = 1_900_000_000_000;
  // The same sum as outside.rs: HMAC-SHA256 with the whole secret, over "time.body".
  const sign = (secret: string, t = now / 1000, text = body) => createHmac("sha256", secret).update(`${t}.${text}`).digest("hex");
  const good = `t=${now / 1000},v1=${sign("hbs_new")}`;
  const check = (signature: string | null, more = {}) => verifyWebhook<{ id: string }>({ body, signature, secret: "hbs_new", now, ...more });
  assert.equal((await check(good)).id, "e1");
  assert.equal((await check(`t=${now / 1000},v1=${sign("hbs_old")},v1=${sign("hbs_new")}`)).id, "e1");
  assert.equal((await check(good, { secret: ["hbs_later", "hbs_new"] })).id, "e1");
  for (const bad of [null, "", "t=1", `t=${now / 1000}`, `t=${now / 1000},v1=${sign("hbs_other")}`, `t=${now / 1000},v1=${sign("hbs_new", now / 1000, "{}")}`, `t=${now / 1000 + 1},v1=${sign("hbs_new")}`, `t=${now / 1000 - 301},v1=${sign("hbs_new", now / 1000 - 301)}`]) {
    await assert.rejects(check(bad), { type: "bad_signature" }, String(bad));
  }
  await assert.rejects(check(good, { secret: "" }), { type: "bad_signature" });
});
