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
  const harbor = createHarbor({ url: `${url}/`, key: "hbp_x", fetch, store });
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
  const harbor = createHarbor({ url, key: "hbp_x", redirect, scopes: ["profile"], fetch, store });
  const to = new URL(await harbor.signIn.address({ from: "https://www.example.com/schedule" }));
  const ask1 = Object.fromEntries(to.searchParams);
  assert.deepEqual([to.pathname, ask1.client_id, ask1.redirect_uri, ask1.code_challenge_method, ask1.scope], ["/v1/oauth/authorize", "hbp_x", redirect, "S256", "profile"]);

  assert.equal(await harbor.signIn.finish(redirect), null);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c&state=somebody-elses`), null);
  assert.equal(seen.length, 0);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c1&state=${ask1.state}`), "https://www.example.com/schedule");
  const sent = Object.fromEntries(new URLSearchParams(seen[0]?.body));
  assert.equal(createHash("sha256").update(sent.code_verifier ?? "").digest("base64url"), ask1.code_challenge);
  assert.deepEqual([sent.code, sent.redirect_uri], ["c1", redirect]);
  assert.equal(await harbor.signIn.finish(`${redirect}?code=c1&state=${ask1.state}`), null);
  await ask(harbor.api.GET("/v1/me"));
  assert.equal(seen[1]?.headers.get("authorization"), "Bearer a1");

  const next = new URL(await harbor.signIn.address());
  await assert.rejects(harbor.signIn.finish(`${redirect}?error=invalid_scope&error_description=No.&state=${next.searchParams.get("state")}`), { type: "invalid_scope", detail: "No." });
});

test("many requests at once refresh once, and a refused refresh signs out", async () => {
  const store = memory();
  const old = JSON.stringify({ access: "a0", refresh: "r0", until: 0, scopes: ["profile"], visit: "v" });
  store.setItem("harbor.hbp_x", old);
  const { seen, fetch } = fake(tokens(1), json({}));
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store });
  await Promise.all([1, 2, 3].map(() => ask(harbor.api.GET("/v1/me"))));
  assert.equal(seen.filter((s) => s.path === "/v1/oauth/token").length, 1);
  assert.equal(harbor.signIn.visit, "v");

  store.setItem("harbor.hbp_x", old);
  let told = 0;
  const no = createHarbor({ url, key: "hbp_x", fetch: fake(json({ type: "invalid_grant" }, 400)).fetch, store });
  no.signIn.watch(() => told++);
  await assert.rejects(ask(no.api.GET("/v1/me")), { type: "signed_out" });
  assert.deepEqual([no.signIn.signedIn, told], [false, 1]);

  // A dropped network is not a sign-out, and the refresh token is not sent twice.
  store.setItem("harbor.hbp_x", old);
  const off = fake(gone);
  const dropped = createHarbor({ url, key: "hbp_x", fetch: off.fetch, store, retry });
  await assert.rejects(ask(dropped.api.GET("/v1/me")), { type: "offline" });
  assert.deepEqual([dropped.signIn.signedIn, off.seen.length], [true, 1]);
});

test("a token that was refused is replaced once, with the same key for the change", async () => {
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: Date.now() + 1e6, scopes: ["bookings"], visit: "v" }));
  const { seen, fetch } = fake(json({ type: "signed_out" }, 401), tokens(1), json({ id: "b1" }, 201));
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store });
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

test("a Harbor without an address gives tokens that are tied to nothing", async () => {
  const { seen, fetch } = fake(json({ error: "address_needed" }, 400), tokens(1), json({}));
  const open = async (address: string, to: string) => `${to}?code=c&state=${new URL(address).searchParams.get("state")}`;
  const harbor = createHarbor({ url, key: "hbp_x", redirect, fetch, store: memory(), device: await phone(), open });
  assert.equal(await harbor.signIn.start(), true);
  await ask(harbor.api.GET("/v1/me"));
  assert.deepEqual(seen.map((s) => [s.headers.has("dpop"), s.headers.get("authorization")]), [[true, null], [false, null], [false, "Bearer a1"]]);
});

test("a member of the system before comes over once a day, and keeps what they have when it says no", async () => {
  const no = json({ type: "sign_in_needed", error: "sign_in_needed", status: 400, detail: "Let the member sign in once with a code by email." }, 400);
  const over = json({ access_token: "a1", refresh_token: "r1", expires_in: 600, scope: "entry bookings", token_type: "DPoP" });
  const { seen, fetch } = fake(no, over, no);
  const store = memory();
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device: await phone() });
  const theirs = { name: "P1", token: "green-lantern" };
  assert.equal(await harbor.signIn.comeOver(theirs), false);
  assert.deepEqual(await Promise.all([harbor.signIn.comeOver(theirs), harbor.signIn.comeOver(theirs)]), [true, true]);
  assert.equal(await harbor.signIn.comeOver(theirs), true);
  assert.equal(seen.length, 2, "asked once at a time, and once a day");
  const sent = new URLSearchParams(seen[1]?.body);
  assert.deepEqual([sent.get("subject_name"), sent.get("subject_token"), sent.get("subject_token_type")], ["P1", "green-lantern", "urn:harbor:token-type:current-system"]);
  assert.ok(seen[1]?.headers.has("dpop") && !String(store.getItem("harbor.hbp_x")).includes("green-lantern"));

  const kept = JSON.parse(String(store.getItem("harbor.hbp_x")));
  store.setItem("harbor.hbp_x", JSON.stringify({ ...kept, cameOver: Date.now() - 86_400_001 }));
  assert.equal(await harbor.signIn.comeOver(theirs), true, "the sign-in of yesterday still stands");
  assert.equal(seen.length, 3);
  // Somebody who signed in by themselves is not asked about again.
  store.setItem("harbor.hbp_x", JSON.stringify({ ...kept, cameOver: undefined }));
  assert.equal(await harbor.signIn.comeOver(theirs), true);
  assert.equal(seen.length, 3);
});

/**
 * A Harbor that knows some names, and says yes or no to each. Whoever signed out in the app may come over again, as
 * `whoever_signed_out_in_the_app_comes_over_again_with_that_phone` in the server's tests shows with the same members.
 */
function knows(...names: string[]) {
  const ended: (string | null)[] = [];
  let busy: Promise<void> | undefined;
  const { seen, fetch } = fake(async (at) => {
    const sent = new URLSearchParams(at.body);
    if (at.path === "/v1/oauth/revoke") {
      ended.push(sent.get("token"));
      return Response.json({});
    }
    await busy;
    const who = sent.get("subject_name") ?? sent.get("code") ?? sent.get("refresh_token")?.slice(2) ?? "";
    if (!names.includes(who)) return Response.json({ error: "sign_in_needed" }, { status: 400 });
    return Response.json({ access_token: `a-${who}`, refresh_token: `r-${who}`, expires_in: 600, scope: "entry bookings", token_type: "DPoP" });
  });
  return { seen, fetch, ended, asked: () => seen.filter((s) => s.path === "/v1/oauth/token").length, slow: (until: Promise<void>) => (busy = until) };
}

test("on a phone that two members share, nobody is signed in as the one before", async () => {
  const { fetch, ended, asked } = knows("ada", "cleo");
  const store = memory();
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device: await phone() });
  const [ada, cleo, dan] = ["ada", "cleo", "dan"].map((name) => ({ name, token: "t" })) as [{ name: string; token: string }, { name: string; token: string }, { name: string; token: string }];
  const now = () => harbor.signIn.token();
  assert.equal(await harbor.signIn.comeOver(ada), true);
  const visit = harbor.signIn.visit;
  assert.equal(await harbor.signIn.comeOver(cleo), true);
  assert.deepEqual([await now(), ended, asked()], ["a-cleo", ["r-ada"], 2]);
  assert.notEqual(harbor.signIn.visit, visit, "what was read for the one before is not shown");
  // Harbor says no to the next one.
  assert.equal(await harbor.signIn.comeOver(dan), false);
  assert.deepEqual([await now(), harbor.signIn.signedIn, ended], [null, false, ["r-ada", "r-cleo"]]);
  // The same name over another connection is somebody else.
  assert.equal(await harbor.signIn.comeOver(ada), true);
  assert.equal(await harbor.signIn.comeOver({ ...ada, connection: "other" }), true);
  assert.equal(asked(), 5);
  // Both at once: each has an answer of its own, and the last one stands.
  assert.deepEqual(await Promise.all([harbor.signIn.comeOver(ada), harbor.signIn.comeOver(dan)]), [true, false]);
  assert.equal(await now(), null);
  await harbor.signIn.comeOver(ada);
  assert.ok(!String(store.getItem("harbor.hbp_x")).includes('"ada"'), "the name itself is not kept");
  // Kept by nobody knows whom, so it ends before anybody is asked about.
  const { theirs: _, ...bare } = JSON.parse(String(store.getItem("harbor.hbp_x")));
  store.setItem("harbor.hbp_x", JSON.stringify(bare));
  assert.equal(await harbor.signIn.comeOver(dan), false);
  assert.equal(await now(), null);
});

test("after a sign-in by email the same member stays, and another one does not", async () => {
  const { fetch, asked, ended } = knows("ada", "cleo", "by-email");
  const open = async (address: string, to: string) => `${to}?code=by-email&state=${new URL(address).searchParams.get("state")}`;
  const store = memory();
  const harbor = createHarbor({ url, key: "hbp_x", redirect, fetch, store, device: await phone(), open });
  const ada = { name: "ada", token: "t" };
  assert.equal(await harbor.signIn.start({ theirs: ada }), true);
  assert.equal(await harbor.signIn.comeOver(ada), true);
  assert.deepEqual([await harbor.signIn.token(), asked()], ["a-by-email", 1], "nobody is asked about");
  // Its next tokens are hers as well.
  assert.equal(await harbor.signIn.token("a-by-email"), "a-by-email");
  assert.deepEqual([await harbor.signIn.comeOver(ada), asked()], [true, 2]);
  assert.equal(await harbor.signIn.comeOver({ name: "dan", token: "t" }), false);
  assert.deepEqual([await harbor.signIn.token(), ended.includes("r-by-email")], [null, true]);
  await harbor.signIn.start({ theirs: ada });
  assert.equal(await harbor.signIn.comeOver({ name: "cleo", token: "t" }), true);
  assert.equal(await harbor.signIn.token(), "a-cleo");
});

test("the client remembers whom it was asked about until they sign out", async () => {
  const { fetch, asked, ended } = knows("by-email", "cleo");
  const open = async (address: string, to: string) => `${to}?code=by-email&state=${new URL(address).searchParams.get("state")}`;
  const store = memory();
  const harbor = createHarbor({ url, key: "hbp_x", redirect, fetch, store, device: await phone(), open });
  const ada = { name: "ada", token: "t", connection: "c1" };
  assert.equal(await harbor.signIn.comeOver(ada), false);
  assert.equal(await harbor.signIn.start(), true);
  assert.deepEqual([await harbor.signIn.comeOver(ada), asked(), ended], [true, 2, []], "her own sign-in stays");
  assert.equal(await harbor.signIn.comeOver({ name: "cleo", token: "t" }), true);
  assert.equal(await harbor.signIn.start({ theirs: ada }), true, "what the app says itself comes first");
  assert.equal(await harbor.signIn.comeOver(ada), true);
  await harbor.signIn.signOut();
  // Nobody knows who signs in now, so it is not taken for hers.
  assert.equal(await harbor.signIn.start(), true);
  assert.equal(JSON.parse(String(store.getItem("harbor.hbp_x"))).theirs, undefined);
});

test("signing out at any moment of coming over leaves nobody signed in", async () => {
  const device = await phone();
  const tick = () => new Promise<void>((done) => setImmediate(done));
  const moments = [...Array(40).keys()].flatMap((n) => [{ n, step: () => Promise.resolve() }, { n, step: tick }]);
  let between = 0;
  for (const { n, step } of moments) {
    const all = knows("ada", "cleo");
    const kept = memory();
    // A phone's store answers later, and so does the network.
    const store = {
      getItem: async (k: string) => { await tick(); return kept.getItem(k); },
      setItem: async (k: string, v: string) => { await tick(); kept.setItem(k, v); },
      removeItem: async (k: string) => { await tick(); kept.removeItem(k); },
    };
    const fetch: typeof globalThis.fetch = async (to, init) => { await tick(); return all.fetch(to, init); };
    const before = createHarbor({ url, key: "hbp_x", fetch, store, device });
    assert.equal(await before.signIn.comeOver({ name: "cleo", token: "t" }), true);
    const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device });
    let done = false;
    const coming = harbor.signIn.comeOver({ name: "ada", token: "t" }).finally(() => (done = true));
    for (let i = 0; i < n; i++) await step();
    if (!done) between++;
    const early = !done;
    await harbor.signIn.signOut();
    const said = await coming;
    await tick();
    assert.deepEqual([harbor.signIn.signedIn, kept.getItem("harbor.hbp_x")], [false, null], `${n}`);
    if (early) assert.equal(said, false, `${n}`);
    // Every sign-in that was made is over at Harbor as well.
    const made = all.seen.filter((s) => s.body.includes("subject_name=ada")).length;
    assert.deepEqual([...new Set(all.ended)].sort(), made ? ["r-ada", "r-cleo"] : ["r-cleo"], `${n}`);
    // And whoever signs in to the app again comes over again, also while the first try is on its way.
    assert.equal(await harbor.signIn.comeOver({ name: "ada", token: "t" }), true);
  }
  assert.ok(between > 45, `${between}`);
});

test("somebody who signs out and in again at once is not given the answer to the first try", async () => {
  const { fetch } = knows("ada");
  const harbor = createHarbor({ url, key: "hbp_x", fetch, store: memory(), device: await phone() });
  const ada = { name: "ada", token: "t" };
  const first = harbor.signIn.comeOver(ada);
  const out = harbor.signIn.signOut();
  const second = harbor.signIn.comeOver(ada);
  assert.deepEqual(await Promise.all([first, out, second]), [false, undefined, true]);
  assert.equal(await harbor.signIn.token(), "a-ada");
});

/** Refresh tokens as Harbor has them: only the last answer to one is good, and using any other ends the sign-in. */
function renews() {
  const tokens = new Map<string, { used: boolean; next?: string }>([["r0", { used: false }]]);
  let [n, over, asked] = [0, false, 0];
  const ended: string[] = [];
  const fetch: typeof globalThis.fetch = async (to, init) => {
    const r = new Request(to, init);
    const sent = new URLSearchParams(await r.text());
    const token = sent.get("refresh_token") ?? sent.get("token") ?? "";
    const no = () => Response.json({ error: "invalid_grant" }, { status: 400 });
    if (r.url.endsWith("/revoke")) {
      ended.push(token);
      over = true;
      return Response.json({});
    }
    asked++;
    const it = tokens.get(token);
    if (!it || over) return no();
    if (it.used) {
      const next = it.next ? tokens.get(it.next) : undefined;
      if (!next || next.used) {
        over = true;
        return no();
      }
      next.used = true;
    }
    n++;
    tokens.set(`r${n}`, { used: false });
    Object.assign(it, { used: true, next: `r${n}` });
    const [access_token, refresh_token] = [`a${n}`, `r${n}`];
    await new Promise((done) => setTimeout(done, Math.random() * 20));
    return Response.json({ access_token, refresh_token, expires_in: 600, scope: "entry", token_type: "DPoP" });
  };
  return { fetch, ended, asked: () => asked, over: () => over };
}

async function withoutLocks(work: () => Promise<void>) {
  Object.defineProperty(navigator, "locks", { value: undefined, configurable: true });
  try {
    await work();
  } finally {
    delete (navigator as { locks?: unknown }).locks;
  }
}

test("tabs that renew at once in a browser without locks all stay signed in", () => withoutLocks(async () => {
  const device = await phone();
  for (const many of [2, 3, 12]) {
    const server = renews();
    const store = memory();
    store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: 0, scopes: [], visit: "v", tied: true }));
    const tabs = Array.from({ length: many }, () => createHarbor({ url, key: "hbp_x", fetch: server.fetch, store, device }));
    for (const [round, stale] of ["a0", "a1", "a2"].entries()) {
      const all = await Promise.all(tabs.map((tab) => tab.signIn.token(stale)));
      assert.deepEqual([...new Set(all)], [`a${round + 1}`], `${many} tabs`);
      assert.deepEqual([server.asked(), server.ended, server.over()], [round + 1, [], false], `${many} tabs`);
    }
    assert.equal(store.getItem("harbor.hbp_x.lock"), null);
  }
}));

test("a tab that was closed while it renewed keeps nobody waiting for long", () => withoutLocks(async () => {
  const server = renews();
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: 0, scopes: [], visit: "v" }));
  store.setItem("harbor.hbp_x.lock", `gone ${Date.now() + 200}`);
  const began = Date.now();
  assert.equal(await createHarbor({ url, key: "hbp_x", fetch: server.fetch, store, device: false }).signIn.token(), "a1");
  assert.ok(Date.now() - began >= 190 && Date.now() - began < 1500);
}));

test("what another tab has of the same sign-in is used, and nothing of it is ended", async () => {
  for (const [visit, gets] of [["v", "a-there"], ["w", null]] as const) {
    const store = memory();
    const put = (access: string, refresh: string, visit: string, until: number) => store.setItem("harbor.hbp_x", JSON.stringify({ access, refresh, until, scopes: [], visit }));
    for (const good of [true, false]) {
      const answer = good ? tokens(1) : json({ error: "invalid_grant" }, 400);
      put("a0", "r0", "v", 0);
      const { seen, fetch } = fake(async (at) => {
        put("a-there", "r-there", visit, Date.now() + 1e6);
        return answer();
      }, json({}));
      const harbor = createHarbor({ url, key: "hbp_x", fetch, store, device: false });
      assert.equal(await harbor.signIn.token(), gets);
      assert.equal(JSON.parse(String(store.getItem("harbor.hbp_x"))).refresh, "r-there", "it stays as it is");
      const ended = seen.filter((s) => s.path === "/v1/oauth/revoke").map((s) => new URLSearchParams(s.body).get("token"));
      // Somebody else signed in meanwhile, so what came for the one before is ended.
      assert.deepEqual(ended, gets === null && good ? ["r1"] : []);
    }
  }
});

test("what one member asked for is not sent as the next one", async () => {
  const { seen, fetch } = knows("ada", "cleo");
  const harbor = createHarbor({
    url, key: "hbp_x", store: memory(), device: await phone(), retry,
    fetch: async (to, init) => {
      if (!(to instanceof Request)) return fetch(to, init);
      if (to.headers.get("authorization") !== "DPoP a-ada") return Response.json({ id: "b1" }, { status: 201 });
      await harbor.signIn.comeOver({ name: "cleo", token: "t" });
      return Response.json({ type: "signed_out", status: 401 }, { status: 401 });
    },
  });
  await harbor.signIn.comeOver({ name: "ada", token: "t" });
  await assert.rejects(ask(harbor.api.POST("/v1/me/bookings", { body: { class_id: "c1" } })), { type: "signed_out" });
  assert.equal(await harbor.signIn.token(), "a-cleo");
  assert.equal(seen.length, 3);
});

test("an answer that comes after somebody signed out signs nobody in", async () => {
  const harbors = knows("ada");
  const store = memory();
  const harbor = createHarbor({ url, key: "hbp_x", fetch: harbors.fetch, store, device: await phone() });
  let go = () => {};
  harbors.slow(new Promise((done) => (go = done)));
  const coming = harbor.signIn.comeOver({ name: "ada", token: "t" });
  while (!harbors.asked()) await new Promise((done) => setTimeout(done, 1));
  await harbor.signIn.signOut();
  go();
  assert.equal(await coming, false);
  assert.deepEqual([harbor.signIn.signedIn, harbors.ended], [false, ["r-ada"]]);

  // The same while new tokens are fetched.
  assert.equal(await harbor.signIn.comeOver({ name: "ada", token: "t" }), true);
  harbors.slow(new Promise((done) => (go = done)));
  const [refreshing, before] = [harbor.signIn.token("a-ada"), harbors.asked()];
  while (harbors.asked() === before) await new Promise((done) => setTimeout(done, 1));
  await harbor.signIn.signOut();
  go();
  assert.equal(await refreshing, null);
  assert.equal(harbor.signIn.signedIn, false);
});

test("signing out ends it here even when the network is gone", async () => {
  const store = memory();
  store.setItem("harbor.hbp_x", JSON.stringify({ access: "a0", refresh: "r0", until: Date.now() + 1e6, scopes: [], visit: "v" }));
  const harbor = createHarbor({ url, key: "hbp_x", fetch: fake(gone).fetch, store });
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
