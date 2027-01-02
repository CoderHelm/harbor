import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

/**
 * Every change is sent with a key that stays the same until Harbor has answered, or a press after a lost answer does it twice.
 * These go without one, each for the reason above it. A new one is added only when doing it twice does nothing.
 */
const WITHOUT = [
  // Only asks, and saves nothing.
  "POST /v1/billing/splits/preview", "POST /v1/billing/by-itself/look", "POST /v1/content/{id}/check", "POST /v1/desk/gift-cards/look", "POST /v1/imports/{id}/mapping/try", "POST /v1/memberships/preview", "POST /v1/memberships/{id}/changes/preview",
  "POST /v1/method-links/read", "POST /v1/moves/{id}/people", "POST /v1/message-kinds/{kind}/preview",
  // Asks with dry_run first. The same routes save with a key.
  "POST /v1/schedule/patterns", "POST /v1/schedule/publish", "POST /v1/seasons/{id}/roll",
  // Names the version it was made for, and the second finds another.
  "PATCH /v1/content/{id}/draft", "DELETE /v1/content/{id}/draft", "POST /v1/content/{id}/ask", "POST /v1/content/{id}/answer", "POST /v1/content/{id}/publish", "PATCH /v1/content/releases/{id}",
  "POST /v1/content/releases/{id}/publish", "PATCH /v1/content/images/{id}", "PATCH /v1/people/{id}", "PATCH /v1/household-people/{id}", "POST /v1/household-people/{id}/leave", "POST /v1/households/{id}/people",
  // Sets something to what it is already, or takes away what is gone.
  "POST /v1/schedule/sessions/{id}/attendance", "PUT /v1/imports/{id}/mapping", "POST /v1/content/{id}/draft", "POST /v1/content/{id}/call-off", "POST /v1/content/{id}/restore", "POST /v1/content/images/{id}/finish", "POST /v1/imports/{id}/arrivals",
  "DELETE /v1/moves/{id}/gates/{gate}/pass", "DELETE /v1/switch-exceptions/{id}", "DELETE /v1/terminals/{id}", "DELETE /v1/session", "DELETE /v1/session/open/{id}", "POST /v1/session/lock", "POST /v1/sign-in/emergency/read",
  // A question to the browser is answered once, and a passkey is added or taken away once.
  "POST /v1/session/passkeys/ask", "POST /v1/session/passkeys", "POST /v1/session/passkeys/prove", "DELETE /v1/session/passkeys/{id}",
  // Asks AWS to look, which the server passes on once a minute however often it is sent.
  "POST /v1/setup/look",
  "POST /v1/desk/waiting/take", "POST /v1/desk/waiting/leave", "POST /v1/unsubscribe/{code}",
  // Refused while the first one is under way.
  "POST /v1/imports/{id}/check", "POST /v1/imports/{id}/load", "POST /v1/updates",
  // The answer holds an address that is given out once, so a repeat has to make a new one. What was begun before stays empty.
  "POST /v1/imports", "POST /v1/content/images", "POST /v1/content/{id}/preview",
  // Before anybody is signed in. The code in a link says who it is.
  "POST /v1/session", "POST /v1/session/begin", "POST /v1/session/return", "POST /v1/method-links/open", "POST /v1/method-links/back",
  "POST /v1/sign/code", "POST /v1/sign/code/check", "POST /v1/sign/electronic",
];

/** These send to routes that are not in the published API, or a file to storage, with a fetch of their own. */
const FETCHES = ["pages/content/images.tsx", "pages/demo.tsx", "pages/front.tsx", "pages/member/data.ts", "pages/schedule/coach.tsx", "pages/send.ts", "pages/team.tsx"];

/** What sends a change without its key, in one file of the web app. */
function wrongIn(name, text, used = new Set()) {
  const found = [];
  const say = (at, what) => found.push(`${name}:${text.slice(0, at).split("\n").length} ${what}`);
  for (const m of text.matchAll(/\b\w+\.(POST|PUT|PATCH|DELETE)\(\s*(?:"([^"]+)")?/g)) {
    let end = m.index + m[0].indexOf("(") + 1;
    for (let depth = 1; depth && end < text.length; end++) depth += { "(": 1, ")": -1 }[text[end]] ?? 0;
    const call = text.slice(m.index, end), route = `${m[1]} ${m[2]}`;
    if (/headers: (key\b|\{ \.\.\.key\b|onceFor\(|\{ "idempotency-key": `\$\{key\[)/.test(call)) continue;
    if (WITHOUT.includes(route)) used.add(route);
    else say(m.index, `${route} is sent without a key. Send it with useKept from kept.ts.`);
  }
  // The shared read function sends something when it is given a body. Working out what would happen saves nothing.
  if (name !== "api.ts") for (const m of text.matchAll(/\bread(?:<[^()]*>)?\(/g)) {
    let end = m.index + m[0].length;
    for (let depth = 1; depth && end < text.length; end++) depth += { "(": 1, ")": -1 }[text[end]] ?? 0;
    const call = text.slice(m.index, end);
    if (/, \{\}, |"(POST|PUT|PATCH|DELETE)"/.test(call) && !/, (key|\{ \.\.\.key, .*\})\)$/.test(call) && !call.includes("dry_run: true")) say(m.index, "is sent without a key. Send it with useKept from kept.ts.");
  }
  if (!["api.ts", "kept.ts"].includes(name)) for (const m of text.matchAll(/\bonce\(\)|\bconst key = useState|useState\(once\)|useRef\(once/g)) say(m.index, "makes a key of its own. Use useKept from kept.ts.");
  if (name !== "api.ts" && !FETCHES.includes(name)) for (const m of text.matchAll(/(?<![\w.])fetch\(/g)) say(m.index, "sends a request past api.ts.");
  return found;
}

test("every change the web app sends keeps its key until Harbor has answered", () => {
  const src = new URL("../src/", import.meta.url), used = new Set();
  const names = readdirSync(src, { recursive: true }).map((n) => n.replaceAll("\\", "/")).filter((n) => /\.tsx?$/.test(n) && n !== "schema.d.ts");
  assert.deepEqual(names.flatMap((n) => wrongIn(n, readFileSync(new URL(n, src), "utf8"), used)), []);
  assert.deepEqual(WITHOUT.filter((r) => !used.has(r)), [], "These are not sent without a key any more. Take them off the list.");
});

test("a new page that forgets the key is found", () => {
  const wrong = (text) => wrongIn("pages/new.tsx", text).length;
  assert.equal(wrong('useKept((_: void, key) => ask(api.POST("/v1/payments", { headers: key, body })))'), 0);
  assert.equal(wrong('ask(api.POST("/v1/payments", { body }))'), 1);
  assert.equal(wrong('ask(api.POST("/v1/payments", { headers: once(), body }))'), 2);
  assert.equal(wrong('const key = once(); ask(api.POST("/v1/payments", { headers: key, body }))'), 1);
  assert.equal(wrong('useKept((_: void, key) => read("/v1/views", {}, { name }, "POST", key))'), 0);
  assert.equal(wrong('read<Saved>("/v1/views", {}, { name })'), 1);
  assert.equal(wrong('fetch("/v1/payments", { method: "POST" })'), 1);
});

/** These go somewhere without a save: signing in, the demo, and the list of things to try in it. */
const GOES = ["pages/demo.tsx", "pages/sign-in.tsx", "pages/try-this.tsx"];

/** What can take somebody away from where they went while a save was on its way, in one page of the web app. */
function pullsIn(name, text) {
  const found = [];
  const say = (at, what) => found.push(`${name}:${text.slice(0, at).split("\n").length} ${what}`);
  if (!GOES.includes(name)) for (const m of text.matchAll(/\buseNavigate\(/g)) say(m.index, "goes to another page by itself. Use useGoAfter from web/src/kept.ts, which leaves people alone who went elsewhere before the save was done.");
  for (const m of text.matchAll(/\[\w*, \w+\] = useSearchParams\(/g)) say(m.index, "changes the address by itself. Use useSearch from web/src/kept.ts, which leaves people alone who went elsewhere before the save was done.");
  // The page around a form stays when the form is closed, so it cannot tell whether somebody still waits for this.
  for (const m of text.matchAll(/\bon(?:Add|Book|Creat|Done|Mad|Sav)\w*=\{[^\n]*?=> [^\n]*?(?<![.\w])go\(/g)) say(m.index, "goes to another page for a form. Call useGoAfter from web/src/kept.ts in the form itself.");
  return found;
}

test("a save takes nobody away from the page they went to", () => {
  const src = new URL("../src/", import.meta.url);
  const names = readdirSync(src, { recursive: true }).map((n) => n.replaceAll("\\", "/")).filter((n) => /^pages\/.*\.tsx?$/.test(n));
  assert.deepEqual(names.flatMap((n) => pullsIn(n, readFileSync(new URL(n, src), "utf8"))), []);
  assert.deepEqual(GOES.filter((n) => !names.includes(n)), [], "These pages are gone. Take them off the list.");
});

test("a new page that pulls people away is found", () => {
  const wrong = (text) => pullsIn("pages/new.tsx", text).length;
  assert.equal(wrong("const go = useGoAfter();"), 0);
  assert.equal(wrong("const go = useNavigate();"), 1);
  assert.equal(wrong("const [query, setQuery] = useSearch(); const [read] = useSearchParams();"), 0);
  assert.equal(wrong("const [query, setQuery] = useSearchParams();"), 1);
  assert.equal(wrong("const [, setQuery] = useSearchParams();"), 1);
  assert.equal(wrong("<Details onDone={(c) => go(`/companies/${c.id}`)} />"), 1);
  assert.equal(wrong("<Form onSave={() => save.go(null)} />"), 0);
});
