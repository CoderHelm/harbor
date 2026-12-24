/** Finds every page of the docs: the ones named in config.mjs, and whatever else is in a section's folder. */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { API, AREAS, MOVED } from "../config.mjs";
import { PARTS } from "./api.mjs";
import { slug } from "./html.mjs";

export const ROOT = join(import.meta.dirname, "../..");
/** The version these pages were written with: the one in the same commit. */
export const VERSION = readFileSync(join(ROOT, "Cargo.toml"), "utf8").match(/^version = "([^"]+)"/m)[1];

/** Front matter is optional: `key: value` lines between two lines of dashes. */
export function read(file) {
  const text = readFileSync(join(ROOT, file), "utf8").replace(/\r\n/g, "\n");
  const top = text.match(/^---\n([\s\S]*?)\n---\n+/);
  const meta = Object.fromEntries((top?.[1] ?? "").split("\n").filter((l) => /^\w+:/.test(l)).map((l) => {
    const [, key, value] = l.match(/^(\w+):\s*(.*)$/);
    return [key, value.replace(/^(["'])(.*)\1$/, "$2")];
  }));
  return { meta, body: text.slice(top?.[0].length ?? 0) };
}

const words = (md) => md.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1").replace(/[*_`]/g, "").replace(/\s+/g, " ").trim();

/** A file that is gone, and the one that took its place. */
export const instead = new Map(Object.values(MOVED).filter(({ to }) => to).map(({ file, to }) => [file, to]));

/** What a file links to or shows that is not in the repository. */
export function gaps(file, body) {
  const text = body.replace(/^( *)(`{3,})[\s\S]*?^\1\2 *$/gm, "").replace(/`[^`\n]*`/g, "");
  return [...text.matchAll(/\]\(([^)\s#]+)(?:#[^)\s]*)?\)/g)].map((m) => m[1]).filter((to) => !/^([a-z]+:|\/)/i.test(to) && !existsSync(join(ROOT, dirname(file), decodeURI(to))) && !instead.has(join(dirname(file), decodeURI(to)))).map((to) => `${file} needs ${to}`);
}
/** What is missing from the folders that wait until they are whole. */
export const WAITING = [];

const listed = AREAS.flatMap((a) => a.sections.map((s) => ({ ...s, area: a.name })));
/** Files that a page is named for already, and the ones the API reference is made of. */
const named = new Set([...listed.flatMap((s) => [...s.pages, ...(s.guides ?? [])].map((p) => p.file)), API.file, ...API.pages.map((p) => p.file)]);
function found({ folder, waits, takes, numbered }) {
  if (!folder || !existsSync(join(ROOT, folder))) return [];
  if (waits) {
    const missing = readdirSync(join(ROOT, folder)).filter((f) => f.endsWith(".md")).flatMap((f) => gaps(`${folder}/${f}`, read(`${folder}/${f}`).body));
    if (missing.length) { if (!WAITING.some((w) => w.folder === folder)) WAITING.push({ folder, missing }); return []; }
  }
  const place = (f) => takes?.findIndex((t) => (t.test ? t.test(f) : `${t}.md` === f)) ?? 0;
  return readdirSync(join(ROOT, folder)).filter((f) => f.endsWith(".md") && !named.has(`${folder}/${f}`) && place(f) >= 0).map((f) => {
    const file = `${folder}/${f}`, { meta, body } = read(file), stem = basename(f, ".md"), home = /^(readme|index)$/i.test(stem);
    const heading = body.match(/^# (.+)$/m)?.[1];
    if (!heading) throw new Error(`${file} needs a "# Heading"`);
    const name = words(meta.menu ?? meta.title ?? heading).replace(numbered ? "" : /^\d+\. /, "");
    const first = body.split(/^# .+$/m)[1].split(/\n{2,}/).map((p) => p.trim()).find((p) => /^[\p{L}*[`"]/u.test(p) && !/^!\[/.test(p));
    const about = words(meta.description ?? first ?? name);
    return { file, name, about: about.length > 170 ? about.slice(0, about.indexOf(". ") + 1 || 170) : about, slug: `${basename(folder)}${home ? "" : `/${slug(stem.replace(/^\d+[-_. ]*/, ""))}`}`, order: home ? -1 : Number(meta.order ?? stem.match(/^\d+/)?.[0] ?? 1e3), place: place(f) };
  }).sort((a, b) => a.place - b.place || a.order - b.order || a.name.localeCompare(b.name));
}

/**
 * The pages before the routes. A page is made of parts of a file under docs/, by their headings, so that no text is written twice.
 * A part of the file that no page names stands on the page with `rest`, so nothing gets lost when somebody adds one.
 */
const partsOf = (file) => read(file).body.split(/^(?=## )/m).slice(1).map((text) => ({ name: text.match(/^## (.+)$/m)[1].trim(), text: text.trim() }));
function rules() {
  const named = new Set(API.pages.flatMap((p) => p.parts ?? []));
  return API.pages.map(({ parts, rest, text, ...page }) => {
    if (!parts) return page;
    const all = partsOf(API.file), own = all.filter((x) => parts.includes(x.name) || (rest && !named.has(x.name)));
    if (!own.length) throw new Error(`${API.file} has none of the parts ${parts.join(", ")} any more. site/config.mjs says which page of the API reference shows which part.`);
    const lead = text ? readFileSync(join(ROOT, "site", text), "utf8").trim() : `# ${page.name}\n\n${page.lead}`;
    const [first, last = ""] = lead.split("<!-- parts -->").map((x) => x.trim());
    return { ...page, file: API.file, parts: own.map((x) => slug(x.name)), body: `${[first, ...own.map((x) => x.text), last].filter(Boolean).join("\n\n")}\n`, meta: { also: page.also } };
  });
}
const folded = (r) => [{ slug: `api/${r.slug}`, name: r.name, about: r.about, resource: r, api: "resource", routes: r.routes }, ...r.routes.map((x) => ({ slug: x.address.slice(6, -1), name: x.title, about: x.says, resource: r, route: x, api: "route" }))]
  .map((p) => ({ ...p, file: "web/openapi.json", body: "", meta: {} }));

export const SECTIONS = listed.flatMap((s) => {
  if (s.api) return [{ name: "Overview", area: s.area, pages: rules() }, { name: "Guides", area: s.area, pages: [...s.guides.map((g) => ({ ...g })), ...found(s)] }, ...PARTS.map((part) => ({ name: part.name, area: s.area, resources: true, pages: part.resources.flatMap(folded) }))];
  const own = found(s), pages = s.pages.map((p) => ({ ...p }));
  return [{ name: s.name, area: s.area, pages: s.first ? [...own, ...pages] : [...pages, ...own] }];
}).filter((s) => s.pages.length);
export const PAGES = SECTIONS.flatMap((s) => s.pages.map((p) => {
  const { meta, body } = p.body !== undefined ? p : read(p.file);
  return Object.assign(p, { section: s.name, area: s.area, path: `/docs/${p.slug}/`, meta, body });
}));
const twice = PAGES.find((p, n) => PAGES.findIndex((q) => q.path === p.path) !== n);
if (twice) throw new Error(`${twice.file} has the same address as another page: ${twice.path}`);

for (const folder of new Set(listed.filter((s) => s.takes && !WAITING.some((w) => w.folder === s.folder)).map((s) => s.folder))) {
  const lost = readdirSync(join(ROOT, folder)).find((f) => f.endsWith(".md") && !PAGES.some((p) => p.file === `${folder}/${f}`));
  if (lost) throw new Error(`${folder}/${lost} is in no menu. Name it under takes in site/config.mjs`);
}

/** The page that shows a part of a file, for a link to that part. `docs/api.md#bookings` is the resource of that name. */
export function partAt(file, hash) {
  if (file === "docs/api.md") { const page = hash && PAGES.find((p) => p.slug === `api/${hash}`); return { page: page || PAGES.find((p) => p.slug === "api"), end: "" }; }
  if (file !== API.file) return null;
  const page = PAGES.find((p) => p.parts?.includes(hash));
  return page ? { page, end: `#${hash}` } : { page: PAGES.find((p) => p.slug === "api/authentication"), end: "" };
}

/** The areas with their sections: each is a tab in the header, and has a menu of its own. */
export const MENU = AREAS.map(({ name }) => ({ name, sections: SECTIONS.filter((s) => s.area === name) })).filter((a) => a.sections.length).map((a) => ({ ...a, path: a.sections[0].pages[0].path }));
