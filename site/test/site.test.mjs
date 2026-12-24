import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import vm from "node:vm";
import { build } from "../build.mjs";
import { MOVED, SITE } from "../config.mjs";
import { OLD_ANCHORS } from "../anchors.mjs";
import { moved, operations, plainResource, request, RESOURCES, response, routePage } from "../lib/api.mjs";
import { AFTER, BEFORE, REFERENCE } from "../reference.mjs";
import { DRAWINGS, filesFor, FOLDER } from "../drawings.mjs";
import { HEADERS, TEMPLATE } from "../infra/headers.mjs";
import { different, otherHeaders, pages as files } from "../infra/live.mjs";
import { store } from "../lib/files.mjs";
import { plain, slug } from "../lib/html.mjs";
import { gaps } from "../lib/pages.mjs";
import { page as render } from "../lib/markdown.mjs";
import { PAGES } from "../lib/pages.mjs";

const dir = mkdtempSync(join(tmpdir(), "harbor-site-"));
after(() => rmSync(dir, { recursive: true, force: true }));
const { pages } = build(dir);
const file = (path) => join(dir, path.endsWith("/") ? `${path}index.html` : path);
const html = new Map(pages.map((p) => [p, readFileSync(file(p), "utf8")]));
const ROUTES = RESOURCES.flatMap((r) => r.routes);
const ids = (text) => new Set([...text.matchAll(/ id="([^"]+)"/g)].map((m) => m[1]));

test("every link inside the site leads somewhere", () => {
  const lost = [];
  for (const [page, text] of html) for (const [, raw] of [...text.matchAll(/(?:href|src|srcset)="([^"]+)"/g)].flatMap(([all, to]) => (all.startsWith("srcset") ? to.split(", ").map((t) => [0, t.split(" ")[0]]) : [[0, to]]))) {
    const url = new URL(raw, SITE + page);
    if (url.origin !== SITE) continue;
    const path = decodeURIComponent(url.pathname);
    if (!existsSync(file(path))) lost.push(`${page} to ${raw}`);
    else if (url.hash && html.has(path) && !ids(html.get(path)).has(decodeURIComponent(url.hash.slice(1)))) lost.push(`${page} to ${raw}, which has no such heading`);
  }
  assert.deepEqual(lost, []);
});

test("a link to the repository names a file that is there", () => {
  const lost = [];
  for (const [page, text] of html) for (const [, path] of text.matchAll(/github\.com\/CoderHelm\/harbor\/blob\/main\/([^"#]+)/g)) if (!existsSync(join(import.meta.dirname, "../..", path))) lost.push(`${page} to ${path}`);
  assert.deepEqual(lost, []);
});

test("no id is used twice on a page", () => {
  for (const [page, text] of html) { const all = [...text.matchAll(/ id="([^"]+)"/g)].map((m) => m[1]); assert.deepEqual(all.filter((x, n) => all.indexOf(x) !== n), [], page); }
});

test("a page loads nothing from anybody else, and runs nothing written into it", () => {
  for (const [page, text] of html) {
    assert.doesNotMatch(text, /<(script|img|iframe|source|video)[^>]+(src|srcset)="(https?:)?\/\//, page);
    assert.doesNotMatch(text, /<script(?![^>]* src=)|<style|\son[a-z]+="| style="/, page);
  }
  for (const f of readdirSync(join(dir, "assets")).filter((f) => /\.(css|js)$/.test(f))) assert.doesNotMatch(readFileSync(join(dir, "assets", f), "utf8"), /url\(["']?https?:|@import|fetch\("https?:/, f);
});

test("every page has a title, a sentence about it, one heading and one address", () => {
  const titles = new Set();
  for (const [page, text] of html) {
    titles.add(text.match(/<title>([^<]+)<\/title>/)[1]);
    assert.match(text, /<meta name="description" content="[^"]{20,}"/, page);
    assert.equal(text.match(/<h1[ >]/g)?.length, 1, page);
    if (page !== "/404.html") assert.ok(text.includes(`<link rel="canonical" href="${SITE}${page}">`), page);
  }
  assert.equal(titles.size, html.size);
  const map = readFileSync(join(dir, "sitemap.xml"), "utf8");
  for (const page of pages) assert.equal(map.includes(`<loc>${SITE}${page}</loc>`), page !== "/404.html", page);
});

test("the words keep to the house style", () => {
  for (const [page, text] of html) assert.doesNotMatch(text.replace(/<(pre|code|svg)[\s\S]*?<\/\1>/g, ""), /[\u2013\u2014\u2190-\u21ff\u2728]|\p{Extended_Pictographic}/u, page);
});

test("a page says what is there: no excuse, and nothing promised for later", () => {
  const not = /not ready to run|what works today|where harbor stands|before (its|the) first release|not open yet|roadmap|opens? later|(is|being|still) (being )?(built|finished) (yet|now)|is being (built|finished)|not (been )?(built|finished|released|open|tried|out|proven)[^.]{0,40} yet|first release is|coming soon|will be able to|in a later release|there (is|are) no \w+ yet/i;
  const said = (text) => plain(text.split(/<(?=(?:pre|svg|script)\b)/).map((part, n) => (n ? part.slice(part.search(/<\/(?:pre|svg|script)>/)) : part)).join(" "));
  assert.equal(said('Now<script>let a = "roadmap";</script> <pre><b>x</b></pre>and <b>then</b>'), "Now and then");
  for (const [page, text] of html) assert.doesNotMatch(said(text), not, page);
});

test("every picture and photograph is used, and every photograph says where it comes from", () => {
  const all = [...html.values()].join(""), from = readFileSync(join(import.meta.dirname, "../photos/README.md"), "utf8");
  for (const f of readdirSync(join(import.meta.dirname, "../photos")).filter((f) => f.endsWith(".webp"))) {
    assert.ok(all.includes(`/assets/${f.replace(".webp", ".")}`), `${f} is on no page`);
    assert.ok(from.includes(`\`${f.replace(/-\d+\.webp$/, "")}\``), `${f} is not in photos/README.md`);
  }
  for (const f of readdirSync(join(import.meta.dirname, "../photos/app"))) assert.ok(all.includes(`/assets/${f.replace(".webp", ".")}`), `app/${f} is on no page`);
});

test("every page of the docs has a Markdown twin, and llms.txt lists them all", () => {
  const list = readFileSync(join(dir, "llms.txt"), "utf8"), lost = [];
  for (const p of PAGES) {
    const twin = `${p.path.slice(0, -1)}.md`;
    assert.ok(list.includes(`(${SITE}${twin})`), twin);
    const text = readFileSync(join(dir, twin), "utf8");
    assert.match(text, /^# /, twin);
    for (const [, path] of text.replace(/```[\s\S]*?```/g, "").matchAll(/\]\(https:\/\/harborforclubs\.com([^)#]+)/g)) if (!existsSync(file(path))) lost.push(`${twin} to ${path}`);
  }
  assert.deepEqual(lost, []);
});

test("an address that is gone sends people to a page that is there", () => {
  for (const old of [...Object.keys(MOVED), ...Object.keys(BEFORE).map((slug) => `api/${slug}`)]) {
    const to = readFileSync(join(dir, `docs/${old}/index.html`), "utf8").match(/http-equiv="refresh" content="0; url=([^"]+)"/)[1];
    assert.ok(html.has(to), `${old} to ${to}`);
  }
});

test("every route of the API has its title and place in reference.mjs, and a page of its own", () => {
  const spec = JSON.parse(readFileSync(join(dir, "openapi.json"), "utf8")), all = REFERENCE.flatMap((p) => p.resources.flatMap((r) => r.routes.map(([id]) => id)));
  assert.deepEqual(operations.filter((id) => !all.includes(id)), [], "These routes are new. Give each a title and a place in site/reference.mjs.");
  assert.deepEqual(all.filter((id) => !operations.includes(id)), [], "These routes are gone from web/openapi.json. Take them out of site/reference.mjs.");
  assert.deepEqual(all.filter((id, n) => all.indexOf(id) !== n), [], "These routes stand in site/reference.mjs twice.");
  for (const p of PAGES.filter((p) => p.route)) {
    const text = html.get(p.path), op = spec.paths[p.route.path][p.route.method.toLowerCase()];
    assert.equal(op.operationId, p.route.id);
    for (const part of ["Response", ...(Object.keys(op.responses).some((s) => s >= 400) ? ["Errors"] : [])]) assert.ok(text.includes(`>${part}</h2>`), `${p.path} has no ${part}`);
    for (const { name } of op.parameters ?? []) assert.ok(text.includes(`<dt><code>${name}</code>`), `${p.path} does not tell of ${name}`);
  }
});

test("a link to the reference as it was leads to the page of that route", () => {
  const to = moved();
  for (const id of operations) assert.ok(html.has(to[id]), id);
  for (const path of Object.values(to)) assert.ok(html.has(path), path);
  assert.equal(to["shape-person"], "/docs/api/people/");
});

test("an example of the reference is one that was asked", () => {
  const asked = JSON.parse(readFileSync(join(import.meta.dirname, "../record/examples.json"), "utf8"));
  assert.deepEqual(Object.keys(asked).filter((n) => !operations.includes(n)), [], "site/record/examples.json has routes that are gone. Run site/record/api.mjs again.");
  for (const [n, e] of Object.entries(asked)) assert.ok(e.status < 400, n);
});

test("an example that is not recorded says so, and shows believable values", () => {
  const { html: text } = routePage(ROUTES.find((r) => r.id === "changeStaff"));
  assert.match(text, /200, example values/);
  const empty = ROUTES.filter((r) => /(&quot;|")string\1/.test(routePage(r).html));
  assert.deepEqual(empty.map((r) => r.id), []);
  // A value that is the word null, or the name of its own field, says that nobody gave one.
  const poor = (v, name, at) => (typeof v === "string" ? (v === "null" || v.toLowerCase() === name.replaceAll("_", " ") || v === name ? [`${at}: ${v}`] : []) : v && typeof v === "object" ? Object.entries(v).flatMap(([k, x]) => poor(x, Array.isArray(v) ? name : k, `${at}.${k}`)) : []);
  assert.deepEqual(poor({ url: "null", to_say: "to say", kind: ["kind"], secret: "secret", token_ref: "token_ref", state: "paid" }, "", "x"), ["x.url: null", "x.to_say: to say", "x.kind.0: kind", "x.secret: secret", "x.token_ref: token_ref"]);
  assert.deepEqual(ROUTES.flatMap((r) => [...poor(request(r).body, "", `${r.id} sends`), ...poor(response(r).value, "", `${r.id} answers`)]), []);
  assert.deepEqual(RESOURCES.flatMap((r) => [...plainResource(r).matchAll(/```json\n([\s\S]*?)\n```/g)].flatMap((m) => poor(JSON.parse(m[1]), "", r.slug))), []);
});

test("the answer to a change has the version after the one that was sent", () => {
  const versions = (v) => (v && typeof v === "object" ? Object.entries(v).flatMap(([k, x]) => (k === "version" && typeof x === "number" ? [x] : versions(x))) : []);
  for (const r of ROUTES) {
    const { version } = request(r), { value, recorded } = response(r);
    if (!version || !value) continue;
    if (recorded) assert.equal(value.version, version + 1, r.id);
    else for (const v of versions(value)) assert.equal(v, version + 1, r.id);
  }
});

test("what a route leaves behind is made of fields its answer has", () => {
  const { components: { schemas }, paths } = JSON.parse(readFileSync(join(import.meta.dirname, "../../web/openapi.json"), "utf8"));
  const names = (s) => (s.items ? names(s.items) : s.$ref ? names(schemas[s.$ref.split("/").pop()]) : [...Object.keys(s.properties ?? {}), ...(s.allOf ?? []).flatMap(names)]);
  const all = new Map(Object.values(paths).flatMap((p) => Object.values(p)).map((op) => [op.operationId, op]));
  for (const [id, after] of Object.entries(AFTER)) {
    const shape = Object.entries(all.get(id).responses).find(([s]) => s < 300)[1].content["application/json"].schema;
    if (!Array.isArray(after)) assert.deepEqual(Object.keys(after).filter((k) => !names(shape).includes(k)), [], id);
    assert.ok(!response(ROUTES.find((r) => r.id === id)).recorded, `${id} is recorded, so AFTER does nothing for it`);
  }
});

test("a heading that was renamed can still be reached at its old address", () => {
  const old = html.get("/docs/using/add-or-correct/");
  assert.match(old, /<h2 id="add-a-member"><span id="add-somebody"><\/span>Add a member/);
  assert.ok(ids(html.get("/docs/members/two-records/")).has("what-can-go-wrong"));
  const headings = new Set(readdirSync(join(import.meta.dirname, "../../docs"), { recursive: true }).filter((f) => f.endsWith(".md")).flatMap((f) => [...readFileSync(join(import.meta.dirname, "../../docs", f), "utf8").matchAll(/^#{2,4} (.+)$/gm)].map((m) => slug(m[1].replace(/[`*]/g, "")))));
  assert.deepEqual(Object.keys(OLD_ANCHORS).filter((now) => !headings.has(now)), [], "site/anchors.mjs names headings that are gone");
});

test("notes, steps, boxes to tick, tabs and named columns are understood", () => {
  const { html: out } = render('> [!WARNING]\n> Stop first.\n\n- [ ] One\n\n```sh tab="curl"\ncurl x\n```\n\n```js tab="Node.js"\nawait fetch("x") // y\n```\n\n| Name | What |\n| --- | --- |\n| a | b |\n', "docs/x.md", {});
  assert.match(out, /<blockquote class="note warning">\s*<p><strong class="kind">Warning\.<\/strong> Stop first/);
  assert.match(out, /<li class="box">One/);
  assert.equal(out.match(/class="tabs"/g).length, 1);
  assert.equal(out.match(/data-tab="/g).length, 2);
  assert.match(out, /<span class="k">await<\/span> <span class="f">fetch<\/span>\(<span class="s">&quot;x&quot;<\/span>\) <span class="c">/);
  assert.match(out, /<td data-name="What" class="short">b/);
  assert.match(render("# A\n\nThe sum:\n\n    one = two + three\n", "docs/x.md", {}).html, /<div class="code"[^>]*><pre tabindex="0"><code>one = two/);
  assert.throws(() => render("[a](nowhere.md)", "docs/x.md", {}), /no such file/);
});

test("a picture has a dark twin, a size and words, or it stops the build", () => {
  const at = mkdtempSync(join(tmpdir(), "harbor-pictures-")), png = Buffer.alloc(33);
  png.writeUInt32BE(800, 16);
  png.writeUInt32BE(400, 20);
  for (const n of ["a-light.png", "a-dark.png"]) writeFileSync(join(at, n), Buffer.concat([png, Buffer.from(n)]));
  const { picture } = store(at), out = picture(join(at, "a-light.png"), "What it shows");
  assert.equal(out.match(/width="400" height="200"/g).length, 2);
  assert.match(out, /class="shot on-dark"/);
  assert.throws(() => picture(join(at, "a-light.png"), " "), /needs words/);
  assert.throws(() => picture(join(at, "b.png"), "b"), /no picture/);
  rmSync(at, { recursive: true });
});

test("a drawing in the docs is the one in drawings.mjs, for GitHub and for the site", () => {
  const root = join(import.meta.dirname, "../.."), folder = join(root, FOLDER), all = new Map(filesFor());
  assert.deepEqual(readdirSync(folder).sort(), [...all.keys()].sort(), "Run npm run draw in site");
  for (const [name, svg] of all) assert.equal(readFileSync(join(folder, name), "utf8"), svg, `${name} is old. Run npm run draw in site`);
  const shown = new Set();
  for (const f of readdirSync(join(root, "docs"), { recursive: true }).filter((f) => f.endsWith(".md"))) {
    const text = readFileSync(join(root, "docs", f), "utf8");
    assert.doesNotMatch(text, /^```mermaid/m, f);
    for (const [block] of text.matchAll(/<picture>[\s\S]*?<\/picture>/g)) {
      const names = [...block.matchAll(/(?:src|srcset)="([^"]+)"/g)].map((m) => m[1]), name = names.at(-1).match(/([\w-]+)-wide-light\.svg$/)[1];
      shown.add(name);
      assert.deepEqual(names.map((n) => n.split("/").at(-1)), ["phone-dark", "phone-light", "wide-dark", "wide-light"].map((end) => `${name}-${end}.svg`), f);
      for (const n of names) assert.ok(existsSync(join(root, "docs", f, "..", n)), `${f} shows ${n}`);
      const { html: out } = render(`# T\n\n${block}\n`, `docs/${f}`, {});
      assert.equal(out.match(/<svg class="(wide|phone)"[^>]* role="img" aria-label="[^"]{60,}"/g)?.length, 2, `${f}: ${name}`);
      assert.doesNotMatch(out, /<img|<picture|<style| style=/);
    }
  }
  assert.deepEqual([...shown].sort(), Object.keys(DRAWINGS).sort(), "each drawing is on a page");
  assert.match(readFileSync(join(dir, "docs/architecture.md"), "utf8"), /!\[A request from staff[^\]]+\]\(https:\/\/harborforclubs\.com\/assets\/request-wide-light\.\w+\.svg\)/);
  assert.throws(() => render('<picture>\n  <img alt="A" src="images/drawings/gone-wide-light.svg">\n</picture>\n', "docs/x.md", {}), /none of that name/);
  assert.throws(() => render("```mermaid\nflowchart TD\n```\n", "docs/x.md", {}), /drawings\.mjs/);
});

test("a folder that waits names each link and picture that is missing, and nothing in code", () => {
  const text = "[a](costs.md#x) [b](gone.md) ![c](images/gone.png) [d](https://example.com) [e](#here) `[f](no.md)`\n\n```md\n[g](no.md)\n```\n";
  assert.deepEqual(gaps("docs/api.md", text), ["docs/api.md needs gone.md", "docs/api.md needs images/gone.png"]);
});

test("security.txt has not run out", () => {
  const until = new Date(readFileSync(join(dir, ".well-known/security.txt"), "utf8").match(/Expires: (.+)/)[1]);
  assert.ok(until > new Date(Date.now() + 30 * 864e5), "give it a new date");
});

test("the front door sends each address to the right place", () => {
  const code = TEMPLATE.match(/FunctionCode: !Sub \|\n([\s\S]*?)\n\n {2}Headers:/)[1].replaceAll("${DomainName}", "harborforclubs.com");
  const ask = (host, uri) => vm.runInNewContext(`${code}; handler(event)`, { event: { request: { uri, headers: { host: { value: host } } } } });
  const goes = (host, uri) => ask(host, uri).headers?.location?.value;
  assert.equal(ask("harborforclubs.com", "/").uri, "/index.html");
  assert.equal(ask("harborforclubs.com", "/docs/api/").uri, "/docs/api/index.html");
  assert.equal(ask("harborforclubs.com", "/card.jpg").uri, "/card.jpg");
  assert.equal(ask("harborforclubs.com", "/.well-known/security.txt").uri, "/.well-known/security.txt");
  assert.equal(goes("harborforclubs.com", "/docs/api"), "https://harborforclubs.com/docs/api/");
  assert.equal(goes("www.harborforclubs.com", "/docs/"), "https://harborforclubs.com/docs/");
  assert.equal(goes("www.harborforclubs.com", "/"), "https://harborforclubs.com/");
  assert.equal(goes("harborforclubs.com", "//example"), "https://harborforclubs.com//example/");
});

test("the check of the live pages finds one that is old, and one that is missing", async () => {
  const folder = mkdtempSync(join(tmpdir(), "harbor-live-"));
  mkdirSync(join(folder, "docs"));
  for (const [name, text] of [["index.html", "home"], ["docs/index.html", "docs"], ["robots.txt", "all"]]) writeFileSync(join(folder, name), text);
  assert.deepEqual(files(folder).map((p) => p.address), ["/", "/docs/", "/robots.txt"]);
  const there = { "https://x/": "home", "https://x/docs/": "older docs" };
  const get = async (url) => (there[url] ? Buffer.from(there[url]) : undefined);
  assert.deepEqual(await different("https://x", folder, get), { looked: 3, wrong: ["/docs/", "/robots.txt"] });
  await assert.rejects(different("https://x", mkdtempSync(join(tmpdir(), "harbor-live-")), get), /Build the site first/);
});

test("the check of the live site names the header that is old", () => {
  // As many as the template adds, so that none is left out of the check.
  assert.equal(Object.keys(HEADERS).length, TEMPLATE.split("SecurityHeadersConfig:")[1].split("\n  Distribution:")[0].match(/Override: true/g).length);
  assert.deepEqual(otherHeaders(new Headers(HEADERS)), []);
  const old = otherHeaders(new Headers({ ...HEADERS, "Content-Security-Policy": "default-src 'none'; script-src 'self'" }));
  assert.equal(old.length, 1);
  assert.match(old[0], /^The header Content-Security-Policy is not the one in site\/infra\/template\.yaml\.\n  people get: default-src 'none'; script-src 'self'\n/);
  const { "X-Frame-Options": _, ...less } = HEADERS;
  assert.match(otherHeaders(new Headers(less)).join(), /X-Frame-Options .*\n  people get: nothing/);
  assert.equal(otherHeaders(undefined).length, 1);
});

test("the styles of the front page touch no other page", () => {
  const css = readFileSync(join(import.meta.dirname, "../styles/home.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const all = [...css.matchAll(/([^{}]+)\{/g)].map((m) => m[1].trim()).filter((s) => !s.startsWith("@")).flatMap((s) => s.split(/,\s*(?![^(]*\))/));
  assert.ok(all.length > 20);
  assert.deepEqual(all.filter((s) => !s.startsWith(".home-page")), []);
});

test("a route that a key does not open shows the header that does", () => {
  const of = (id) => routePage(ROUTES.find((r) => r.id === id)).html.replace(/<[^>]+>/g, "");
  for (const [id, header, value] of [["readMe", "Authorization", "MEMBER_TOKEN"], ["listPublicClubs", "X-Harbor-Key", "HARBOR_APP_KEY"], ["openSignLink", "X-Harbor-Link", "SIGNING_LINK"], ["machineCheck", "X-Harbor-Machine", "MACHINE_KEY"], ["pairMachine", "X-Harbor-Pair", "PAIRING_CODE"]]) {
    const page = of(id);
    assert.ok(page.includes(`Needs the header ${header}`) && page.includes(value), id);
    assert.ok(!page.includes("X-Api-Key"), id);
  }
});
