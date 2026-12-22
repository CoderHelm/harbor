/** Finds every page of the docs: the ones named in config.mjs, and whatever else is in a section's folder. */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { DOCS } from "../config.mjs";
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

/** What a file links to or shows that is not in the repository. */
export function gaps(file, body) {
  const text = body.replace(/^( *)(`{3,})[\s\S]*?^\1\2 *$/gm, "").replace(/`[^`\n]*`/g, "");
  return [...text.matchAll(/\]\(([^)\s#]+)(?:#[^)\s]*)?\)/g)].map((m) => m[1]).filter((to) => !/^([a-z]+:|\/)/i.test(to) && !existsSync(join(ROOT, dirname(file), decodeURI(to)))).map((to) => `${file} needs ${to}`);
}
/** What is missing from the folders that wait until they are whole. */
export const WAITING = [];

const named = new Set(DOCS.flatMap((s) => s.pages.map((p) => p.file)));
function found({ folder, waits }) {
  if (!existsSync(join(ROOT, folder))) return [];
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

export const SECTIONS = DOCS.map((s) => {
  const own = found(s);
  return { name: s.name, pages: s.first ? [...own, ...s.pages] : [...s.pages, ...own] };
}).filter((s) => s.pages.length);
export const PAGES = SECTIONS.flatMap((s) => s.pages.map((p) => {
  const { meta, body } = read(p.file);
  return Object.assign(p, { section: s.name, path: `/docs/${p.slug}/`, meta, body, building: meta.building === "true" });
}));
const twice = PAGES.find((p, n) => PAGES.findIndex((q) => q.path === p.path) !== n);
if (twice) throw new Error(`${twice.file} has the same address as another page: ${twice.path}`);
