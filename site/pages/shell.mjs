import { REPO, SITE } from "../config.mjs";
import { esc } from "../lib/html.mjs";
import { MENU, PAGES } from "../lib/pages.mjs";

export const mark = `<svg class="mark" viewBox="0 0 26 26" aria-hidden="true" focusable="false"><path d="M4 23V11a9 9 0 0 1 18 0v12" fill="none" stroke="currentColor" stroke-width="4"/><path d="M11 23v-9h4v9z" fill="currentColor"/></svg>`;

export function shell({ title, about, path, body, kind = "", asset, robots, front = false, markdown }) {
  const inDocs = kind.startsWith("docs-page"), url = SITE + path, full = front ? title : `${title} · Harbor`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(full)}</title>
<meta name="description" content="${esc(about)}">
${robots ? `<meta name="robots" content="${robots}">` : `<link rel="canonical" href="${url}">`}${markdown ? `\n<link rel="alternate" type="text/markdown" href="${markdown}">` : ""}
<meta property="og:site_name" content="Harbor"><meta property="og:type" content="website"><meta property="og:title" content="${esc(title)}"><meta property="og:description" content="${esc(about)}"><meta property="og:url" content="${url}"><meta property="og:image" content="${SITE}/card.jpg"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta property="og:image:alt" content="Harbor. Club software that belongs to your club."><meta name="twitter:card" content="summary_large_image">
<meta name="color-scheme" content="light dark">
<link rel="icon" href="/favicon.svg" type="image/svg+xml"><link rel="icon" href="/favicon.png" sizes="48x48"><link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="preload" href="${asset("figtree.woff2")}" as="font" type="font/woff2" crossorigin>
<script src="${asset("theme.js")}"></script>
<link rel="stylesheet" href="${asset("site.css")}">
<script src="${asset("site.js")}" defer></script>
</head>
<body class="${kind}">
<a class="skip" href="#main">Skip to the text</a>
<header class="bar"><div class="wrap">
<a class="home" href="/">${mark}Harbor</a>
<nav aria-label="Main"><a href="/docs/"${path.startsWith("/docs/") ? ' aria-current="true"' : ""}>Docs</a><a href="${REPO}">GitHub</a></nav>
${inDocs ? find : ""}<button class="theme" type="button" hidden>Dark</button>
</div></header>${inDocs ? strip(path) : ""}
${inDocs ? `<div class="wrap frame ${kind.split(" ")[1] ?? "guide"}">${side(path)}<div><main id="main" tabindex="-1">${body}</main>${end}</div></div>` : `<main id="main" tabindex="-1">${body}</main>`}
${inDocs ? "" : `<footer class="foot"><div class="wrap">
<p class="home">${mark}Harbor</p>
<nav aria-label="More"><a href="/docs/">Docs</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a></nav>
<p class="says">Open source under Apache 2.0. Tidewater and everybody in it are invented. This site does not track you.</p>
</div></footer>`}
</body></html>`;
}

const current = (path) => MENU.find((a) => a.sections.some((s) => s.pages.some((p) => p.path === path)));
const link = (p, path) => `<li><a href="${p.path}"${p.path === path ? ' aria-current="page"' : ""}>${esc(p.name)}</a></li>`;
const list = (pages, path) => `<ul>${pages.map((p) => link(p, path)).join("")}</ul>`;
/** Every part of the docs in one look, and the pages of the part one is in. An area with a single part needs no name above it. */
const areas = (path, group) => MENU.map((a) => `${a.sections.length > 1 ? `<p>${esc(a.name)}</p>` : ""}${a.sections.map(({ name, pages }) => `<details name="${group}"${a.sections.length > 1 ? "" : ' class="alone"'}${pages.some((p) => p.path === path) ? " open" : ""}><summary>${esc(a.sections.length > 1 ? name : a.name)}</summary>${list(pages, path)}</details>`).join("")}`).join("");
const find = `<button class="find" type="button" hidden><span>Search the docs</span><kbd>K</kbd></button>`;
const side = (path) => `<nav class="side" aria-label="Docs">${areas(path, "side")}</nav>`;
/** The end of every page of the docs. The black foot of the site would weigh more than most pages. */
const end = `<footer class="end"><nav aria-label="More"><a href="/">Front page</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a></nav><p>Open source under Apache 2.0. Tidewater and everybody in it are invented.</p></footer>`;

/** The white bar of a phone with the whole menu and the search, and the box the search opens at every width. */
function strip(path) {
  const here = current(path);
  return `<div class="strip"><div class="wrap">
<details class="menu"><summary>${here ? esc(here.name) : "All pages"}</summary><nav aria-label="All pages">${path === "/docs/" ? "" : `<a class="first" href="/docs/">Docs home</a>`}${areas(path, "menu")}</nav></details>
<button class="find" type="button" hidden><span>Search</span><kbd>K</kbd></button></div></div>
<dialog class="search" aria-label="Search the docs"><form method="dialog"><input type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="false" aria-controls="found" aria-autocomplete="list"><button>Close</button></form><p class="count" role="status"></p><ul id="found" role="listbox" aria-label="Pages"></ul></dialog>`;
}

const facts = ({ time, who, needs }, inline) => {
  const rows = [["Takes", time], ["Who can", who], ["You need", needs]].filter(([, v]) => v);
  return rows.length ? `<dl class="facts">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${inline(v)}</dd></div>`).join("")}</dl>` : "";
};

export function docs({ page, html, headings, inline }) {
  const near = current(page.path).sections.flatMap((s) => s.pages), n = near.indexOf(page), before = near[n - 1], after = near[n + 1];
  const here = headings.filter((h) => h.level <= 3 && !h.quiet), twin = `${page.path.slice(0, -1)}.md`;
  const print = page.meta.print === "true" ? `<button class="print" type="button" hidden>Print</button>` : "";
  const top = `<div class="top"><p class="where">${esc(page.section)}</p><p class="tools">${print}<button class="copy-page" type="button" data-from="${twin}" hidden>Copy as Markdown</button></p></div>`;
  const list = `<ul>${here.map((h) => `<li class="l${h.level}"><a href="#${h.id}">${esc(h.text)}</a></li>`).join("")}</ul>`;
  const small = here.length > 2 ? `<details class="toc-small"><summary>On this page</summary>${list}</details>` : "";
  // The facts and the short list of parts stand after the first words of the page.
  const lead = /(<h1>[\s\S]*?<\/h1>\s*(?:<p>[\s\S]*?<\/p>)?)/;
  const tell = `${REPO}/issues/new?title=${encodeURIComponent(`Docs: ${page.name}`)}&body=${encodeURIComponent(`Page: ${SITE}${page.path}\n\nWhat is wrong or missing:\n`)}`;
  return `<div class="page">
<article class="prose">${top}${html.replace(lead, (first) => first + facts(page.meta, inline) + small)}
<nav class="turn" aria-label="Next and previous">${before ? `<a href="${before.path}"><span>Previous</span>${esc(before.name)}</a>` : "<span></span>"}${after ? `<a class="after" href="${after.path}"><span>Next</span>${esc(after.name)}</a>` : ""}</nav>
<p class="about-page"><a href="${esc(tell)}">Something wrong or missing?</a>${page.api ? "" : `<a href="${REPO}/edit/main/${page.file}">Edit this page</a>`}<a href="${twin}">View as Markdown</a>${page.meta.version ? `<span>Harbor ${esc(page.meta.version)}</span>` : ""}</p></article>
${here.length > 1 ? `<nav class="toc" aria-label="On this page"><h2>On this page</h2>${list}</nav>` : ""}
</div>`;
}

const ICONS = {
  hosted: `<rect x="3" y="5" width="22" height="16" rx="2.5"/><path d="M3 10h22M9.5 25h9"/>`,
  own: `<rect x="4" y="4" width="20" height="8" rx="2.5"/><rect x="4" y="16" width="20" height="8" rx="2.5"/><path d="M8.5 8h.01M8.5 20h.01"/>`,
  club: `<path d="M4 24V12.5a10 10 0 0 1 20 0V24M11 24v-7.5h6V24M2 24h24"/>`,
  desk: `<path d="M5 20a9 9 0 0 1 18 0zM3 24h22M14 11V7M11.5 7h5"/>`,
  code: `<path d="m9.5 8-6 6 6 6M18.5 8l6 6-6 6M16 5l-4 18"/>`,
  systems: `<circle cx="14" cy="14" r="4"/><path d="M14 3v4M14 21v4M3 14h4M21 14h4M6.2 6.2 9 9M19 19l2.8 2.8M21.8 6.2 19 9M9 19l-2.8 2.8"/>`,
};

/** The first page asks who you are and what you want to do. Every page is in the menu. */
export function docsHome() {
  const at = (slug) => { const p = PAGES.find((x) => x.slug === slug); if (!p) throw new Error(`The first page of the docs names ${slug}, and there is no such page`); return p; };
  const card = (icon, title, text, links) => `<section class="card"><svg viewBox="0 0 28 28" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[icon]}</svg><h3>${title}</h3><p>${text}</p><ul>${links.map(([slug, words]) => `<li><a href="${at(slug).path}">${words}</a></li>`).join("")}</ul></section>`;
  const often = [
    ["using/find-somebody", "By name, phone, email or card, from any page."],
    ["memberships/undo", "Every change ahead, and how to call it off."],
    ["schedule/find-cover", "When a coach is sick, on the same day."],
    ["moving-in", "Send the files you have, and see that nothing is lost."],
    ["developers/keys-and-rules", "What holds for every route of the API."],
    ["events", "Let your own software know what happened."],
  ];
  return `<div class="front">
<header><h1>Harbor docs</h1><p>Members, families, memberships, bills and classes. How to work with Harbor, move to it, run it and build on it.</p>
<button class="find large" type="button" hidden><span>Search, such as “freeze”</span><kbd>K</kbd></button></header>
<section><h2>Two ways to begin</h2><div class="cards">
${card("hosted", "Hosted by us", "We run the servers and you open Harbor in a browser. The demo is the same program.", [["start/look-around", "Look around the demo"], ["start/your-account-or-ours", "Compare the two ways"]])}
${card("own", "On your own", "Harbor runs in your own AWS account, free and open source. Try it on your computer first.", [["try-it", "Run it on your machine"], ["install", "Host it yourself on AWS"]])}
</div></section>
<section><h2>What brings you here</h2><div class="cards">
${card("club", "You run a club", "See what Harbor does, and what it takes to move.", [["start/what-harbor-does", "What Harbor does"], ["how-a-move-goes", "How a move goes"], ["costs", "What it costs to run"]])}
${card("desk", "You work at the desk", "One page for each thing you do in a day.", [["start/first-day", "Your first day"], ["schedule/book-somebody", "Book somebody into a class"], ["memberships/freeze", "Freeze a membership"]])}
${card("code", "You build software", "Use members and classes from your own programs.", [["developers/first-call", "Make your first call"], ["developers/book-a-class", "Book a class from your website"], ["api", "Every route, with examples"]])}
${card("systems", "You look after the systems", "Sign-in, updates and backups of your own install.", [["signing-in", "How sign-in works"], ["updating", "Update"], ["backups", "Back up and restore"]])}
</div></section>
<section><h2>Often looked for</h2><div class="cards small">
${often.map(([slug, words]) => `<a class="card" href="${at(slug).path}"><strong>${esc(at(slug).name)}</strong><span>${words}</span></a>`).join("")}
</div></section>
</div>`;
}
