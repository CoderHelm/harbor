/** Finds every page of the docs: the ones named in config.mjs, and whatever else is in a section's folder. */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { API, AREAS, groupOf, MOVED } from "../config.mjs";
import { slug } from "./html.mjs";

export const ROOT = join(import.meta.dirname, "../..");
/** The version these pages were written with: the one in the same commit. */
export const VERSION = readFileSync(join(ROOT, "Cargo.toml"), "utf8").match(/^version = "([^"]+)"/m)[1];
export const SPEC_TEXT = readFileSync(join(ROOT, "web/openapi.json"), "utf8"), SPEC = JSON.parse(SPEC_TEXT);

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
const named = new Set(listed.flatMap((s) => s.pages.map((p) => p.file)));
function found({ folder, waits }) {
  if (!folder || !existsSync(join(ROOT, folder))) return [];
  if (waits) {
    const missing = readdirSync(join(ROOT, folder)).filter((f) => f.endsWith(".md")).flatMap((f) => gaps(`${folder}/${f}`, read(`${folder}/${f}`).body));
    if (missing.length) { WAITING.push({ folder, missing }); return []; }
  }
  return readdirSync(join(ROOT, folder)).filter((f) => f.endsWith(".md") && !named.has(`${folder}/${f}`)).map((f) => {
    const file = `${folder}/${f}`, { meta, body } = read(file), stem = basename(f, ".md"), home = /^(readme|index)$/i.test(stem);
    const heading = body.match(/^# (.+)$/m)?.[1];
    if (!heading) throw new Error(`${file} needs a "# Heading"`);
    const name = words(meta.menu ?? meta.title ?? heading).replace(/^\d+\. /, "");
    const first = body.split(/^# .+$/m)[1].split(/\n{2,}/).map((p) => p.trim()).find((p) => /^[\p{L}*[`"]/u.test(p) && !/^!\[/.test(p));
    const about = words(meta.description ?? first ?? name);
    return { file, name, about: about.length > 170 ? about.slice(0, about.indexOf(". ") + 1 || 170) : about, slug: `${basename(folder)}${home ? "" : `/${slug(stem.replace(/^\d+[-_. ]*/, ""))}`}`, order: home ? -1 : Number(meta.order ?? stem.match(/^\d+/)?.[0] ?? 1e3) };
  }).sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
}

/** A page for each thing one wants to do with the API. What the code calls a group and nobody placed gets a page too. */
function reference() {
  const used = [...new Set(Object.entries(SPEC.paths).flatMap(([path, m]) => Object.values(m).map((op) => groupOf(path, op.tags?.[0]))))];
  const placed = new Set(API.flatMap((g) => g.tags));
  const groups = [...API, ...used.filter((t) => !placed.has(t)).map((t) => ({ slug: slug(t), name: t, about: `What the API has for ${t.toLowerCase()}.`, tags: [t] }))];
  return groups.filter((g) => g.tags.some((t) => used.includes(t))).map((g) => ({ ...g, slug: `api/${g.slug}`, api: g.tags, file: "web/openapi.json", body: `# ${g.name}\n\n${g.about}\n\n<!-- api -->\n`, meta: {} }));
}

export const SECTIONS = listed.map((s) => {
  const own = found(s), pages = [...s.pages.map((p) => ({ ...p })), ...(s.api ? reference() : [])];
  return { name: s.name, area: s.area, pages: s.first ? [...own, ...pages] : [...pages, ...own] };
}).filter((s) => s.pages.length);
export const PAGES = SECTIONS.flatMap((s) => s.pages.map((p) => {
  const { meta, body } = p.api ? p : read(p.file);
  return Object.assign(p, { section: s.name, area: s.area, path: `/docs/${p.slug}/`, meta, body, building: meta.building === "true" });
}));
const twice = PAGES.find((p, n) => PAGES.findIndex((q) => q.path === p.path) !== n);
if (twice) throw new Error(`${twice.file} has the same address as another page: ${twice.path}`);

/** The areas with their sections, as the menus show them. Each leads to its first page. */
export const MENU = AREAS.map(({ name }) => ({ name, sections: SECTIONS.filter((s) => s.area === name) })).filter((a) => a.sections.length).map((a) => ({ ...a, path: a.sections[0].pages[0].path }));
