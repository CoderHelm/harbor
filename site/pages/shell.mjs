import { REPO, SITE } from "../config.mjs";
import { esc } from "../lib/html.mjs";
import { MENU, PAGES, VERSION } from "../lib/pages.mjs";

export const mark = `<svg class="mark" viewBox="0 0 26 26" aria-hidden="true" focusable="false"><path d="M4 23V11a9 9 0 0 1 18 0v12" fill="none" stroke="currentColor" stroke-width="4"/><path d="M11 23v-9h4v9z" fill="currentColor"/></svg>`;

export function shell({ title, about, path, body, kind = "", asset, robots, front = false, markdown }) {
  const url = SITE + path, full = front ? title : `${title} · Harbor`;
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
<button class="theme" type="button" hidden>Dark</button>
</div></header>${kind.startsWith("docs-page") ? strip(path) : ""}
<main id="main" tabindex="-1">${body}</main>
<footer class="foot"><div class="wrap">
<p class="home">${mark}Harbor</p>
<nav aria-label="More"><a href="/docs/">Docs</a><a href="/docs/roadmap/">Roadmap</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a></nav>
<p class="says">Open source under Apache 2.0. Tidewater and everybody in it are invented. This site does not track you.</p>
</div></footer>
</body></html>`;
}

const current = (path) => MENU.find((a) => a.sections.some((s) => s.pages.some((p) => p.path === path)));
const link = (p, path) => `<li><a href="${p.path}"${p.path === path ? ' aria-current="page"' : ""}>${esc(p.name)}</a></li>`;
const lists = (area, path) => area.sections.map(({ name, pages }) => `${area.sections.length > 1 ? `<p>${esc(name)}</p>` : ""}<ul>${pages.map((p) => link(p, path)).join("")}</ul>`).join("");

/** The white bar of the docs: the areas on a wide screen, the whole menu on a phone, and search on both. */
function strip(path) {
  const here = current(path);
  return `<div class="strip"><div class="wrap">
<details class="menu"><summary>${here ? esc(here.name) : "All pages"}</summary><nav aria-label="All pages">${path === "/docs/" ? "" : `<a class="first" href="/docs/">Docs home</a>`}${MENU.map((a) => `<details${a === here ? " open" : ""}><summary>${esc(a.name)}</summary>${lists(a, path)}</details>`).join("")}</nav></details>
<nav class="areas" aria-label="Docs"><a class="name" href="/docs/"${path === "/docs/" ? ' aria-current="page"' : ""}>Docs</a>${MENU.map((a) => `<a href="${a.path}"${a === here ? ' aria-current="true"' : ""}>${esc(a.name)}</a>`).join("")}</nav>
<button class="find" type="button" hidden><span>Search<i> the docs</i></span><kbd>K</kbd></button></div></div>
<dialog class="search" aria-label="Search the docs"><form method="dialog"><input type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="false" aria-controls="found" aria-autocomplete="list"><button>Close</button></form><p class="count" role="status"></p><ul id="found" role="listbox" aria-label="Pages"></ul></dialog>`;
}

const facts = ({ time, who, needs }, inline) => {
  const rows = [["Takes", time], ["Who can", who], ["You need", needs]].filter(([, v]) => v);
  return rows.length ? `<dl class="facts">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${inline(v)}</dd></div>`).join("")}</dl>` : "";
};

export function docs({ page, html, headings, inline }) {
  const near = current(page.path).sections.flatMap((s) => s.pages), n = near.indexOf(page), before = near[n - 1], after = near[n + 1];
  const here = headings.filter((h) => h.level <= 3 && !h.quiet), version = page.meta.version ?? VERSION, twin = `${page.path.slice(0, -1)}.md`;
  const print = page.meta.print === "true" ? `<button class="print" type="button" hidden>Print</button>` : "";
  const top = `<div class="top"><p class="where">${esc(page.section)}</p><p class="tools">${print}<button class="copy-page" type="button" data-from="${twin}" hidden>Copy as Markdown</button></p></div>`;
  const list = `<ul>${here.map((h) => `<li class="l${h.level}"><a href="#${h.id}">${esc(h.text)}</a></li>`).join("")}</ul>`;
  const small = here.length > 2 ? `<details class="toc-small"><summary>On this page</summary>${list}</details>` : "";
  // The facts and the short list of parts stand after the first words of the page.
  const lead = /(<h1>[\s\S]*?<\/h1>\s*(?:<p>[\s\S]*?<\/p>)?)/;
  const tell = `${REPO}/issues/new?title=${encodeURIComponent(`Docs: ${page.name}`)}&body=${encodeURIComponent(`Page: ${SITE}${page.path}\n\nWhat is wrong or missing:\n`)}`;
  return `<div class="docs wrap${page.api ? " reference" : ""}">
<nav class="side" aria-label="${esc(page.area)}">${lists(current(page.path), page.path)}</nav>
<article class="prose">${top}${html.replace(lead, (first) => first + facts(page.meta, inline) + small)}
<nav class="turn" aria-label="Next and previous">${before ? `<a href="${before.path}"><span>Previous</span>${esc(before.name)}</a>` : "<span></span>"}${after ? `<a class="after" href="${after.path}"><span>Next</span>${esc(after.name)}</a>` : ""}</nav>
<p class="about-page"><a href="${esc(tell)}">Something wrong or missing?</a>${page.api ? "" : `<a href="${REPO}/edit/main/${page.file}">Edit this page</a>`}<a href="${twin}">View as Markdown</a><span>Harbor ${esc(version)}${version === VERSION ? ", before its first release" : ""}</span></p></article>
${here.length > 1 ? `<nav class="toc" aria-label="On this page"><h2>On this page</h2>${list}</nav>` : ""}
</div>`;
}

/** The first page asks who you are and what you want to do. Every page is in the menu. */
export function docsHome() {
  const at = (slug) => { const p = PAGES.find((x) => x.slug === slug); if (!p) throw new Error(`The first page of the docs names ${slug}, and there is no such page`); return p; };
  const door = (title, text, links) => `<section class="door"><h3>${title}</h3><p>${text}</p><ul>${links.map(([slug, words]) => `<li><a href="${at(slug).path}">${words}</a></li>`).join("")}</ul></section>`;
  return `<div class="front wrap">
<header><h1>Harbor docs</h1><p>Harbor runs a club: its members and families, their memberships, the bills and the schedule. It is new, and not ready to run a club yet.</p>
<button class="find large" type="button" hidden><span>Search, such as “freeze” or “price increase”</span><kbd>K</kbd></button></header>
<section><h2>Two ways to begin</h2><div class="doors two">
<section class="door"><h3>Hosted by us</h3><p>We run Harbor for you, keep it up to date and look after the backups. This opens later. Until then, the demo shows you all of it with an invented club.</p><ul><li><a href="${at("start/look-around").path}">Look around the demo</a></li><li><a href="${at("start/your-account-or-ours").path}">Compare the two</a></li></ul></section>
<section class="door"><h3>On your own</h3><p>You run Harbor in your own AWS account. It is the same program, free and open source. To try it first, run it on your own computer.</p><ul><li><a href="${at("install").path}">Host it yourself on AWS</a></li><li><a href="${at("try-it").path}">Run it on your machine</a></li></ul></section>
</div></section>
<section><h2>What brings you here</h2><div class="doors three">
${door("You run a club", "See what Harbor does, what a move takes and what it costs.", [["start/look-around", "Look around in ten minutes"], ["how-a-move-goes", "Plan a move from your current system"], ["moving-in", "Bring your data in"], ["costs", "What it costs to run"], ["taking-data-out", "Take everything out again"]])}
${door("You work at the desk", "One page for each thing you do in a day.", [["start/first-day", "Your first day"], ["using/find-somebody", "Find somebody"], ["memberships/freeze", "Freeze a membership"], ["schedule/book-somebody", "Book somebody into a class"], ["schedule/find-cover", "Find cover for a coach"]])}
${door("You build software", "Put the timetable on your website, or connect another system.", [["developers/first-call", "Your first call, in a minute"], ["developers/book-a-class", "Book a class from your website"], ["api", "Every route, with examples"], ["developers/keys-and-rules", "Keys, permissions and repeats"], ["events", "Hear about changes"]])}
</div></section>
<p class="also">You look after the systems of a club? Start with <a href="${at("install").path}">installing on AWS</a>, <a href="${at("signing-in").path}">how staff sign in</a> and <a href="${at("backups").path}">backups</a>.</p>
</div>`;
}
