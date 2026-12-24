// Walks both sign-in examples against a running Harbor.
import { execFileSync, spawn } from "node:child_process";
import { readdirSync, readFileSync, mkdtempSync } from "node:fs";
const D = process.cwd(), H = "http://localhost:4764", files = process.env.HARBOR_FILES;
const link = execFileSync(`${D}/target/debug/harbor`, ["sign-in-link", "grace@example.com", "--name", "Grace Lin", "--url", H]).toString().match(/https?:\/\/\S+/)[0];
const jars = {};
async function go(who, url, init = {}) {
  const jar = (jars[who] ??= new Map());
  const host = new URL(url).host;
  const headers = { ...(init.headers ?? {}), cookie: [...jar].filter(([k]) => k.startsWith(host)).map(([k, v]) => `${k.slice(host.length + 1)}=${v}`).join("; ") };
  const r = await fetch(url, { ...init, headers, redirect: "manual" });
  for (const c of r.headers.getSetCookie()) { const [k, v] = c.split(";")[0].split(/=(.*)/s); jar.set(`${host} ${k}`, v); }
  return { status: r.status, to: r.headers.get("location"), text: await r.text(), headers: r.headers };
}
const staffHeaders = { "x-harbor-request": "1", origin: H };
import { pathToFileURL } from "node:url";
console.log("link", link.replace(/=.*/, "=..."));
const u = new URL(link); 
const token = u.hash.slice(1).replace(/^.*=/, "") || u.searchParams.get("token") || u.pathname.split("/").pop();
let r = await go("staff", `${H}/v1/session`, { method: "POST", headers: { ...staffHeaders, "content-type": "application/json" }, body: JSON.stringify({ token }) });
console.log("staff", r.status, r.status > 299 ? r.text : "");
const api = async (m, p, body, h = {}) => { const r = await go("staff", H + p, { method: m, headers: { ...staffHeaders, "content-type": "application/json", "idempotency-key": crypto.randomUUID(), ...h }, body: body && JSON.stringify(body) }); if (r.status > 299) throw new Error(`${m} ${p} ${r.status} ${r.text}`); return r.text && JSON.parse(r.text); };
const now = await api("GET", "/v1/member-sign-in"); 
console.log("address", now.address);
await api("PUT", "/v1/member-sign-in", { address: H, passkeys: true, password: "off" }, { "if-match": `"${now.version}"` });
const SITE = "http://localhost:45181";
const app = await api("POST", "/v1/apps", { name: "Example", origins: [SITE], redirects: [`${SITE}/back`], scopes: ["profile"], clubs: null, may_join: false });
const { secret } = await api("POST", `/v1/apps/${app.id}/secret`, {});
const email = `ex.${Date.now()}@example.com`;
await api("POST", "/v1/people", { first_name: "Ona", last_name: "Field", birth_date: "1990-04-02", email });

const run = (...a) => { try { return execFileSync("node", [`${D}/examples/sign-in/own-sign-in.mjs`, ...a], { cwd: `${S}ma-own`, env: { ...process.env, HARBOR: H, KEY: app.key, SECRET: secret } }).toString(); } catch (e) { return `FAILED ${e.stderr}`; } };
const S = process.cwd() + "/try/";
const made = JSON.parse(run("keys"));
console.log("saved", (await api("PUT", `/v1/apps/${app.id}/own-sign-in`, made)) && "yes");
console.log("first", run("member-42"));
const { createHash, randomBytes, createPrivateKey, sign, randomUUID } = await import("node:crypto");
const verifier = randomBytes(32).toString("base64url");
const q = new URLSearchParams({ response_type: "code", client_id: app.key, redirect_uri: `${SITE}/back`, scope: "profile", state: "s", code_challenge: createHash("sha256").update(verifier).digest("base64url"), code_challenge_method: "S256" });
r = await go("m", `${H}/v1/oauth/authorize?${q}`); while (r.to) r = await go("m", new URL(r.to, H).href);
const form = (p, o) => go("m", `${H}${p}`, { method: "POST", headers: { origin: H, "content-type": "application/x-www-form-urlencoded" }, body: new URLSearchParams(o) });
const id = r.text.match(/name="attempt" value="([^"]+)"/)[1];
r = await form("/v1/oauth/email", { attempt: id, email, by: "code" });
await new Promise((r) => setTimeout(r, 300));
const mail = readdirSync(`${files}/mail`).map((f) => readFileSync(`${files}/mail/${f}`, "utf8")).find((t) => t.startsWith(`To: ${email}\n`));
r = await form("/v1/oauth/code", { attempt: id, code: mail.match(/ is (\d{4} \d{4})\./)[1] });
if (!r.to) r = await form("/v1/oauth/go-on", { attempt: id });
const code = new URL(r.to).searchParams.get("code");
const t = await (await fetch(`${H}/v1/oauth/token`, { method: "POST", body: new URLSearchParams({ grant_type: "authorization_code", code, redirect_uri: `${SITE}/back`, code_verifier: verifier, client_id: app.key, client_secret: secret }) })).json();
const b = (v) => Buffer.from(JSON.stringify(v)).toString("base64url"), n = Math.floor(Date.now() / 1000);
const text = `${b({ alg: "ES256", kid: "2026-01", typ: "JWT" })}.${b({ iss: made.issuer, aud: H, sub: "member-42", iat: n, exp: n + 120, jti: randomUUID() })}`;
const token2 = `${text}.${sign("sha256", Buffer.from(text), { key: createPrivateKey(readFileSync(`${S}ma-own/own-sign-in.key`)), dsaEncoding: "ieee-p1363" }).toString("base64url")}`;
const linked = await fetch(`${H}/v1/me/identity`, { method: "POST", headers: { authorization: `Bearer ${t.access_token}`, "content-type": "application/json", "idempotency-key": randomUUID() }, body: JSON.stringify({ token: token2 }) });
console.log("link", linked.status, await linked.text());
console.log("then", run("member-42"));
console.log("another member", run("member-43"));
