import { REPO, SITE } from "../config.mjs";
import { method } from "../lib/api.mjs";
import { esc } from "../lib/html.mjs";
import { MENU, PAGES } from "../lib/pages.mjs";

export const mark = `<svg class="mark" viewBox="0 0 26 26" aria-hidden="true" focusable="false"><path d="M4 23V11a9 9 0 0 1 18 0v12" fill="none" stroke="currentColor" stroke-width="4"/><path d="M11 23v-9h4v9z" fill="currentColor"/></svg>`;

export function shell({ title, about, path, body, kind = "", asset, robots, front = false, counted = true, markdown }) {
  const inDocs = kind.startsWith("docs-page"), url = SITE + path, full = front ? title : `${title} · Harbor`;
  return `<!doctype html>
<html lang="en"${inDocs ? "" : ' class="light"'}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(full)}</title>
<meta name="description" content="${esc(about)}">
${robots ? `<meta name="robots" content="${robots}">` : `<link rel="canonical" href="${url}">`}${markdown ? `\n<link rel="alternate" type="text/markdown" href="${markdown}">` : ""}
<meta property="og:site_name" content="Harbor"><meta property="og:type" content="website"><meta property="og:title" content="${esc(title)}"><meta property="og:description" content="${esc(about)}"><meta property="og:url" content="${url}"><meta property="og:image" content="${SITE}/card.jpg"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta property="og:image:alt" content="Harbor. Club management software for members, billing and classes"><meta name="twitter:card" content="summary_large_image">
<meta name="color-scheme" content="${inDocs ? "light dark" : "light"}">
<link rel="icon" href="/favicon.svg" type="image/svg+xml"><link rel="icon" href="/favicon.png" sizes="48x48"><link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="preload" href="${asset("inter.woff2")}" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="${asset("site.css")}">
<script src="${asset("site.js")}" defer></script>${counted ? `\n<script src="${asset("analytics.js")}" type="module"></script>` : ""}
</head>
<body class="${kind}">
<a class="skip" href="#main">Skip to the text</a>
<header class="bar">
<a class="home" href="/">${mark}Harbor</a>
${inDocs ? `<nav aria-label="Docs">${tabs(path)}</nav>` : `<nav aria-label="Main"><a href="/docs/">Docs</a><a href="${REPO}">GitHub</a></nav>`}
${inDocs ? find : ""}${inDocs ? git : ""}</header>${inDocs ? strip(path) : ""}
${inDocs ? `<div class="frame ${kind.split(" ")[1] ?? "guide"}">${side(path)}<div class="room"><main id="main" tabindex="-1">${body}</main>${end}</div></div>` : `<main id="main" tabindex="-1">${body}</main>`}
${inDocs ? "" : `<footer class="foot"><div class="wrap">
<p class="home">${mark}Harbor</p>
<nav aria-label="More"><a href="/docs/">Docs</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a><button class="cookies" type="button" hidden>Cookie settings</button></nav>
<p class="says">Open source under Apache 2.0. Tidewater and everyone in it are invented.</p>
</div></footer>`}
</body></html>`;
}

const FRONT = "/docs/";
/** The area a page is in. The first page of the docs belongs to the guides. */
const current = (path) => MENU.find((a) => a.sections.some((s) => s.pages.some((p) => p.path === path))) ?? MENU[0];
const first = (area) => (area === MENU[0] ? FRONT : area.path);
const link = (p, path) => `<li><a href="${p.path}"${p.path === path ? ' aria-current="page"' : ""}>${esc(p.name)}</a></li>`;
const tabs = (path) => MENU.map((a) => `<a href="${first(a)}"${a === current(path) ? ' aria-current="true"' : ""}>${esc(a.name)}</a>`).join("");

/** A resource is one line of the menu. The one that is being read has its routes under it. */
function resource(r, routes, path) {
  const open = r.path === path || routes.some((p) => p.path === path);
  return `<li>${`<a href="${r.path}"${r.path === path ? ' aria-current="page"' : open ? ' class="open"' : ""}>${esc(r.name)}</a>`}${open ? `<ul>${routes.map((p) => `<li><a href="${p.path}"${p.path === path ? ' aria-current="page"' : ""}><span>${esc(p.name)}</span>${method(p.route.method, true)}</a></li>`).join("")}</ul>` : ""}</li>`;
}
const section = ({ name, pages, resources }, path) => `<p>${esc(name)}</p><ul>${resources ? pages.filter((p) => p.api === "resource").map((r) => resource(r, pages.filter((p) => p.api === "route" && p.resource === r.resource), path)).join("") : pages.map((p) => link(p, path)).join("")}</ul>`;
const menu = (area, path) => `${area === MENU[0] ? `<ul class="front-link"><li><a href="${FRONT}"${path === FRONT ? ' aria-current="page"' : ""}>Overview</a></li></ul>` : ""}${area.sections.map((s) => section(s, path)).join("")}`;

const find = `<button class="find" type="button" hidden><span>Search</span><kbd>K</kbd></button>`;
const git = `<a class="git" href="${REPO}">GitHub</a>`;
const side = (path) => `<nav class="side" aria-label="${esc(current(path).name)}">${menu(current(path), path)}</nav>`;
/** The end of every page of the docs. */
const end = `<footer class="end"><nav aria-label="More"><a href="/">Front page</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a><button class="cookies" type="button" hidden>Cookie settings</button></nav><p>Open source under Apache 2.0. Tidewater and everyone in it are invented.</p></footer>`;

/** The bar of a phone with every menu and the search, and the box the search opens at every width. */
function strip(path) {
  const here = current(path);
  return `<div class="strip"><details class="menu"><summary>${esc(here.name)}</summary><nav aria-label="All pages">${MENU.map((a) => `<details name="menu"${a === here ? " open" : ""}><summary>${esc(a.name)}</summary>${menu(a, path)}</details>`).join("")}</nav></details>
<button class="find" type="button" hidden><span>Search</span></button></div>
<dialog class="search" aria-label="Search the docs"><form method="dialog"><input type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="false" aria-controls="found" aria-autocomplete="list"><button>Close</button></form><p class="count" role="status"></p><ul id="found" role="listbox" aria-label="Pages"></ul></dialog>`;
}

const facts = ({ time, who, needs }, inline) => {
  const rows = [["Takes", time], ["Who can", who], ["You need", needs]].filter(([, v]) => v);
  return rows.length ? `<dl class="facts">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${inline(v)}</dd></div>`).join("")}</dl>` : "";
};

export function docs({ page, html, headings, inline }) {
  const near = current(page.path).sections.flatMap((s) => s.pages), n = near.indexOf(page), before = near[n - 1], after = near[n + 1];
  const here = headings.filter((h) => h.level <= 3), twin = `${page.path.slice(0, -1)}.md`, wide = page.api;
  const print = page.meta.print === "true" ? `<button class="print" type="button" hidden>Print</button>` : "";
  const where = page.route ? `<a href="${page.resource.path}">${esc(page.resource.name)}</a>` : page.area === "API" && !page.api && page.section === "Overview" || page.api ? "API reference" : esc(page.section);
  const top = `<div class="top"><p class="where">${where}</p><p class="tools">${print}<button class="copy-page" type="button" data-from="${twin}" hidden>Copy as Markdown</button></p></div>`;
  const list = `<ul>${here.map((h) => `<li class="l${h.level}"><a href="#${h.id}">${esc(h.text)}</a></li>`).join("")}</ul>`;
  const toc = !wide && here.length > 1, small = toc && here.length > 2 ? `<details class="toc-small"><summary>On this page</summary>${list}</details>` : "";
  // The facts and the short list of parts stand after the first words of the page.
  const lead = /(<h1>[\s\S]*?<\/h1>\s*(?:<p>[\s\S]*?<\/p>)?)/;
  const tell = `${REPO}/issues/new?title=${encodeURIComponent(`Docs: ${page.name}`)}&body=${encodeURIComponent(`Page: ${SITE}${page.path}\n\nWhat is wrong or missing:\n`)}`;
  return `<div class="page">
<article class="prose">${top}${wide ? html : html.replace(lead, (first) => first + facts(page.meta, inline) + small)}
<nav class="turn" aria-label="Next and previous">${before ? `<a href="${before.path}"><span>Previous</span>${esc(before.name)}</a>` : "<span></span>"}${after ? `<a class="after" href="${after.path}"><span>Next</span>${esc(after.name)}</a>` : ""}</nav>
<p class="about-page"><a href="${esc(tell)}">Report a mistake</a>${page.api ? "" : `<a href="${REPO}/edit/main/${page.file}">Edit this page</a>`}<a href="${twin}">View as Markdown</a>${page.meta.version ? `<span>Harbor ${esc(page.meta.version)}</span>` : ""}</p></article>
${toc ? `<nav class="toc" aria-label="On this page"><h2>On this page</h2>${list}</nav>` : ""}
</div>`;
}

/** The first page: a search, and links by what one wants to do. Every page is in the menus. */
const TASKS = [
  ["Get started", "What Harbor is, and a first look at it.", ["start/what-harbor-does", "start/look-around", "start/first-day", "try-it"]],
  ["Work at the desk", "The things that are done every day.", ["using/find-somebody", "memberships/sell", "memberships/freeze", "schedule/book-somebody", "schedule/check-in"]],
  ["Run a club", "The timetable, prices, and who may do what.", ["schedule/weekly-plan", "schedule/find-cover", "memberships/raise-a-price", "members/companies", "staff/roles"]],
  ["Migrate to Harbor", "From the first file to the day of the switch.", ["how-a-move-goes", "moving-in", "import-format", "taking-data-out"]],
  ["Run it yourself", "In your own AWS account.", ["install", "costs", "updating", "backups", "signing-in"]],
  ["Build with the API", "Use members, classes and bookings in your own programs.", ["api", "api/authentication", "developers/first-call", "developers/book-a-class", "events"]],
];
export function docsHome() {
  const at = (slug) => { const p = PAGES.find((x) => x.slug === slug); if (!p) throw new Error(`The first page of the docs names ${slug}, and there is no such page`); return p; };
  return `<div class="front">
<header><h1>Harbor documentation</h1><p>How to use Harbor at a club, move to it, run it, and build on its API.</p>
<button class="find large" type="button" hidden><span>Search the docs</span><kbd>K</kbd></button></header>
<div class="tasks">${TASKS.map(([name, says, slugs]) => `<section><h2>${name}</h2><p>${says}</p><ul>${slugs.map((s) => `<li><a href="${at(s).path}">${esc(s === "api" ? "API introduction" : at(s).name)}</a></li>`).join("")}</ul></section>`).join("")}</div>
</div>`;
}
