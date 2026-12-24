// A website with a server of its own: the browser holds a cookie, and only this server holds Harbor's tokens.
// Run it with Node 22 or newer, and nothing else:
//   HARBOR=http://localhost:4601 KEY=hbp_... SECRET=hbc_... node server.mjs
// HARBOR is the address saved in Harbor under Settings, Members' sign-in. Set SITE to the address people see when it is not http://localhost:5180.
import { createHash, randomBytes } from "node:crypto";
import { createServer } from "node:http";

const { HARBOR = "http://localhost:4601", KEY, SECRET, PORT = "5180", SITE = `http://localhost:${PORT}` } = process.env;
if (!KEY || !SECRET) throw new Error("Set KEY and SECRET to those of your app in Harbor.");
const BACK = `${SITE}/back`;

const random = () => randomBytes(32).toString("base64url");
// Use a database for these in production.
const begun = new Map();
const visits = new Map();
// Anybody can begin a sign-in, so those nobody finished go, the oldest first.
const MOST = 10_000;

// On https a browser takes a __Host- cookie from this site alone, and sends it nowhere else.
const safe = new URL(SITE).protocol === "https:";
const called = (name) => (safe ? `__Host-${name}` : name);
const cookie = (request, name) => request.headers.cookie?.split("; ").find((c) => c.startsWith(`${called(name)}=`))?.slice(called(name).length + 1);
const keep = (name, value, seconds) => `${called(name)}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${seconds}${safe ? "; Secure" : ""}`;

async function tokens(fields) {
  const response = await fetch(`${HARBOR}/v1/oauth/token`, {
    method: "POST",
    headers: { authorization: `Basic ${Buffer.from(`${KEY}:${SECRET}`).toString("base64")}` },
    body: new URLSearchParams(fields),
  });
  const body = await response.json();
  if (!response.ok) throw Object.assign(new Error(body.error_description), { kind: body.error });
  return { access: body.access_token, refresh: body.refresh_token, until: Date.now() + (body.expires_in - 20) * 1000 };
}

// One refresh at a time for each visit, since a refresh token works once.
async function access(visit) {
  if (visit.until > Date.now()) return visit.access;
  visit.busy ??= tokens({ grant_type: "refresh_token", refresh_token: visit.refresh })
    .then((made) => Object.assign(visit, made))
    .finally(() => (visit.busy = null));
  return (await visit.busy).access;
}

const pages = {
  "GET /": async (request) => {
    const visit = visits.get(cookie(request, "visit"));
    if (!visit) return { html: `<a href="/sign-in">Sign in</a>` };
    const response = await fetch(`${HARBOR}/v1/me`, { headers: { authorization: `Bearer ${await access(visit)}` } });
    // Signed out by the member or the club since the last page.
    if (response.status === 401) throw Object.assign(new Error("signed out"), { kind: "invalid_grant" });
    if (!response.ok) return { status: 502, html: "Harbor did not answer. Try again in a moment." };
    const me = await response.json();
    const name = String(me.first_name).replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
    return { html: `Hello ${name}. <form method="post" action="/sign-out"><button>Sign out</button></form>` };
  },

  "GET /sign-in": async () => {
    const [id, state, verifier] = [random(), random(), random()];
    begun.set(id, { state, verifier });
    if (begun.size > MOST) begun.delete(begun.keys().next().value);
    const to = new URL("/v1/oauth/authorize", HARBOR);
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    to.search = new URLSearchParams({
      response_type: "code", client_id: KEY, redirect_uri: BACK, scope: "profile", state, code_challenge: challenge, code_challenge_method: "S256",
    });
    return { to: to.href, cookie: keep("begun", id, 1800) };
  },

  "GET /back": async (request, url) => {
    const mine = begun.get(cookie(request, "begun"));
    begun.delete(cookie(request, "begun"));
    // Not the answer to what this browser asked.
    if (!mine || mine.state !== url.searchParams.get("state")) return { status: 400, html: "Start again." };
    if (url.searchParams.get("iss") !== HARBOR) return { status: 400, html: "This answer is not from HARBOR. Is that the address saved under Settings, Members' sign-in?" };
    if (url.searchParams.has("error")) return { status: 400, html: "You were not signed in." };
    const made = await tokens({ grant_type: "authorization_code", code: url.searchParams.get("code"), redirect_uri: BACK, code_verifier: mine.verifier });
    const id = random();
    visits.set(id, made);
    return { to: "/", cookie: keep("visit", id, 30 * 86_400) };
  },

  "POST /sign-out": async (request) => {
    const id = cookie(request, "visit");
    const visit = visits.get(id);
    visits.delete(id);
    if (visit) await fetch(`${HARBOR}/v1/oauth/revoke`, { method: "POST", body: new URLSearchParams({ client_id: KEY, client_secret: SECRET, token: visit.refresh }) });
    return { to: "/", cookie: keep("visit", "", 0) };
  },
};

createServer(async (request, response) => {
  const url = new URL(request.url, SITE);
  let page;
  try {
    page = (await pages[`${request.method} ${url.pathname}`]?.(request, url)) ?? { status: 404, html: "Not here." };
  } catch (error) {
    // Only this says that the sign-in has ended. After anything else, such as no answer, the next try may work.
    if (error.kind === "invalid_grant") {
      visits.delete(cookie(request, "visit"));
      page = { html: `<a href="/sign-in">Sign in</a>`, cookie: keep("visit", "", 0) };
    } else {
      console.error(error);
      page = { status: 502, html: "Harbor did not answer. Try again in a moment." };
    }
  }
  const headers = { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" };
  if (page.cookie) headers["set-cookie"] = page.cookie;
  if (page.to) headers.location = page.to;
  response.writeHead(page.to ? 303 : (page.status ?? 200), headers).end(page.html);
}).listen(Number(PORT), "127.0.0.1", () => console.log(`Open ${SITE}`));
