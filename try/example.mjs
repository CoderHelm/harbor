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
const cur = await go("staff", `${H}/v1/apps`, { headers: staffHeaders }); const v = JSON.parse(cur.text).find((x) => x.id === app.id).version;
await api("PUT", `/v1/apps/${app.id}/proof`, { needs_key: false }, { "if-match": `"${v}"` });
const email = `ex.${Date.now()}@example.com`;
await api("POST", "/v1/people", { first_name: "Ona", last_name: "Field", birth_date: "1990-04-02", email });
const server = spawn("node", [`${D}/examples/sign-in/server.mjs`], { env: { ...process.env, HARBOR: H, KEY: app.key, SECRET: secret, PORT: "45181" }, stdio: "inherit" });
await new Promise((r) => setTimeout(r, 1000));
try {
  const start = [...(await go("m", `${SITE}/`)).text.matchAll(/(?:href|action)="([^"]+)"/g)].map((m) => m[1]); console.log("home links", start);
  r = await go("m", SITE + start[0]); console.log("begin", r.status, r.to?.slice(0, 60));
  r = await go("m", r.to); while (r.to) r = await go("m", new URL(r.to, H).href);
  const attempt = (t) => t.match(/name="attempt" value="([^"]+)"/)[1];
  const form = (p, o) => go("m", `${H}${p}`, { method: "POST", headers: { origin: H, "content-type": "application/x-www-form-urlencoded" }, body: new URLSearchParams(o) });
  r = await form("/v1/oauth/email", { attempt: attempt(r.text), email, by: "code" }); 
  const id = attempt(r.text);
  await new Promise((r) => setTimeout(r, 300));
  const mail = readdirSync(`${files}/mail`).map((f) => readFileSync(`${files}/mail/${f}`, "utf8")).find((t) => t.startsWith(`To: ${email}\n`));
  r = await form("/v1/oauth/code", { attempt: id, code: mail.match(/ is (\d{4} \d{4})\./)[1] });
  console.log("back", r.status, r.to?.replace(/(code|state)=[^&]+/g, "$1=..."), r.to ? "" : r.text.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").slice(-300));
  if (!r.to) { console.log(r.text.match(/<form[^>]*>[\s\S]*?<\/form>/g)?.at(-1)); const f = r.text.match(/<form[^>]*>[\s\S]*?<\/form>/g).at(-1); const o = Object.fromEntries([...f.matchAll(/name="([^"]+)" value="([^"]*)"/g)].map((m) => [m[1], m[2]])); r = await form(f.match(/action="([^"]+)"/)[1], o); console.log("skip", r.status); }
  const back = r.to;
  const forged = new URL(back); forged.searchParams.set("iss", "https://other.example.com");
  r = await go("m", back); console.log("site", r.status, r.to, r.headers.getSetCookie().map((c) => c.replace(/=[^;]+/, "=...")));
  console.log("page", (await go("m", `${SITE}/`)).text.slice(0, 200));
  r = await go("m", back); console.log("again", r.status, r.text.slice(0, 60));
  await api("DELETE", `/v1/apps/${app.id}`).then(() => console.log("app ended"));
  r = await go("m", `${SITE}/`); console.log("after end", r.status, r.text.slice(0, 120));
} finally { server.kill(); }
