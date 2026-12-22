import { REPO, SITE } from "../config.mjs";
import { esc } from "../lib/html.mjs";
import { PAGES, SECTIONS, VERSION } from "../lib/pages.mjs";

export const mark = `<svg class="mark" viewBox="0 0 26 26" aria-hidden="true" focusable="false"><path d="M4 23V11a9 9 0 0 1 18 0v12" fill="none" stroke="currentColor" stroke-width="4"/><path d="M11 23v-9h4v9z" fill="currentColor"/></svg>`;

export function shell({ title, about, path, body, kind = "", asset, robots, front = false, markdown }) {
  const url = SITE + path, full = front ? title : `${title} · Harbor`, status = path === "/docs/status/";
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
<nav aria-label="Main"><a href="/docs/"${path.startsWith("/docs/") && !status ? ' aria-current="true"' : ""}>Docs</a><a href="/docs/status/"${status ? ' aria-current="page"' : ""}>What works today</a><a href="${REPO}">GitHub</a></nav>
<button class="theme" type="button" hidden>Dark</button>
</div></header>
<main id="main" tabindex="-1">${body}</main>
<footer class="foot"><div class="wrap">
<p class="home">${mark}Harbor</p>
<nav aria-label="More"><a href="/docs/">Docs</a><a href="/docs/status/">What works today</a><a href="/docs/roadmap/">Roadmap</a><a href="${REPO}">GitHub</a><a href="/docs/reporting/">Report a security problem</a><a href="/privacy/">Privacy</a></nav>
<p class="says">Open source under Apache 2.0. Tidewater and everybody in it are invented. This site does not track you.</p>
</div></footer>
</body></html>`;
}

const soon = (p) => (p.building ? ' <span class="soon">being built</span>' : "");
const menu = (path, all = false) => SECTIONS.map(({ name, pages }) => `<details${all || pages.some((p) => p.path === path) ? " open" : ""}><summary>${name}</summary><ul>${pages.map((p) => `<li><a href="${p.path}"${p.path === path ? ' aria-current="page"' : ""}>${esc(p.name)}${soon(p)}</a></li>`).join("")}</ul></details>`).join("");
const search = `<button class="find" type="button" hidden><span>Search the docs</span><kbd>K</kbd></button>
<dialog class="search" aria-label="Search the docs"><form method="dialog"><input type="search" placeholder="Search the docs" aria-label="Search the docs" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="false" aria-controls="found" aria-autocomplete="list"><button>Close</button></form><p class="count" role="status"></p><ul id="found" role="listbox" aria-label="Pages"></ul></dialog>`;
const side = (path, name) => `<div class="side">${search}<details class="menu"><summary>${esc(name)}</summary><nav aria-label="Docs">${menu(path, path === "/docs/")}</nav></details></div>`;

export function docs({ page, html, headings }) {
  const n = PAGES.indexOf(page), before = PAGES[n - 1], after = PAGES[n + 1];
  const here = headings.filter((h) => h.level <= 3 && !h.quiet), version = page.meta.version ?? VERSION;
  const notice = page.building ? `<div class="note"><p><strong class="kind">Being built.</strong> What this page describes is not in Harbor yet. <a href="/docs/status/">What works today</a></p></div>` : "";
  const print = page.meta.print === "true" ? `<p class="to-print"><button class="pill print" type="button" hidden>Print this page</button></p>` : "";
  return `<div class="docs wrap">
${side(page.path, page.name)}
<article class="prose"><p class="where">${esc(page.section)}</p>${html.replace("</h1>", `</h1>${print}${notice}`)}
<nav class="turn" aria-label="Next and previous">${before ? `<a href="${before.path}"><span>Previous</span>${esc(before.name)}</a>` : "<span></span>"}${after ? `<a class="after" href="${after.path}"><span>Next</span>${esc(after.name)}</a>` : ""}</nav>
<p class="about-page">Written for Harbor ${esc(version)}${version === VERSION ? ", before its first release" : ""}. <span><a href="${REPO}/edit/main/${page.file}">Edit this page</a><a href="${page.path.slice(0, -1)}.md">Markdown</a></span></p></article>
${here.length > 1 ? `<nav class="toc" aria-label="On this page"><h2>On this page</h2><ul>${here.map((h) => `<li class="l${h.level}"><a href="#${h.id}">${esc(h.text)}</a></li>`).join("")}</ul></nav>` : ""}
</div>`;
}

export function docsHome({ status }) {
  const moving = SECTIONS.find((s) => s.name === "Moving to Harbor").pages[0];
  return `<div class="docs wrap">${side("/docs/", "All pages")}
<article class="prose index"><h1>Harbor docs</h1>
<div class="intro">${status.short}</div>
<p class="go"><a class="pill black" href="${moving.path}">Moving to Harbor</a><a class="pill" href="/docs/try-it/">Try it on your machine</a></p>
${SECTIONS.map(({ name, pages }) => `<section><h2>${name}</h2><dl>${pages.map((p) => `<div><dt><a href="${p.path}">${esc(p.name)}</a>${soon(p)}</dt><dd>${esc(p.about)}</dd></div>`).join("")}</dl></section>`).join("")}</article></div>`;
}
