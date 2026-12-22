/** Builds the whole site into dist/. Run it with `npm run build`. */
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { MOVED, SAME, SITE } from "./config.mjs";
import { api, plainRoutes, routesOf } from "./lib/api.mjs";
import { store } from "./lib/files.mjs";
import { esc, noComments, plain } from "./lib/html.mjs";
import { codeBlock, page as render, twin } from "./lib/markdown.mjs";
import { MENU, PAGES, SPEC_TEXT, WAITING } from "./lib/pages.mjs";
import { home } from "./pages/home.mjs";
import { docs, docsHome, shell } from "./pages/shell.mjs";

const HERE = dirname(fileURLToPath(import.meta.url)), REPO_ROOT = join(HERE, "..");
const read = (path) => readFileSync(join(HERE, path), "utf8");

export function build(dist = join(HERE, "dist")) {
  rmSync(dist, { recursive: true, force: true });
  const write = (path, text) => { const to = join(dist, path); mkdirSync(dirname(to), { recursive: true }); writeFileSync(to, text); };
  cpSync(join(HERE, "static"), dist, { recursive: true });

  const files = store(dist), { picture } = files, names = {};
  const asset = (name) => names[name];
  names["figtree.woff2"] = files.keep("figtree.woff2", readFileSync(join(HERE, "node_modules/@fontsource-variable/figtree/files/figtree-latin-wght-normal.woff2")));
  names["site.css"] = files.keep("site.css", ["base", "home", "docs"].map((f) => read(`styles/${f}.css`)).join("\n").replace("FIGTREE", asset("figtree.woff2")));
  names["theme.js"] = files.keep("theme.js", read("client/theme.js"));
  /** A photograph across the page. photos/README.md says where each comes from. */
  const photo = (name, alt, { first = false, half = false } = {}) => {
    const [small, large] = half ? [files.file(join(HERE, `photos/${name}-960.webp`))] : [1100, 2200].map((w) => files.file(join(HERE, `photos/${name}-${w}.webp`)));
    const { url, size: [w, h] } = large ?? small;
    return `<div class="photo"><img src="${url}"${large ? ` srcset="${small.url} 1100w, ${large.url} 2200w" sizes="100vw"` : ""} width="${w}" height="${h}" alt="${esc(alt)}" ${first ? 'fetchpriority="high"' : 'loading="lazy"'} decoding="async"></div>`;
  };

  /** A few words of Markdown, without the paragraph around them. */
  const inline = (file) => (text) => render(text, file, { picture }).html.trim().replace(/^<p>|<\/p>$/g, "");
  write("openapi.json", SPEC_TEXT);

  const pages = [], index = [], whole = [];
  const add = (path, options) => { pages.push({ path, ...options }); };
  add("/", { title: "Harbor: club software that belongs to your club", front: true, kind: "home-page", about: "Members, families, memberships and classes in one place. Open source, hosted by us or run in your own AWS account. Use it while your current system still decides, and switch when you are ready.", body: home({ photo, code: codeBlock }) });
  add("/docs/", { title: "Docs", about: "How to use Harbor at a club, move to it, run it on AWS and build on its API.", kind: "docs-page docs-front", body: docsHome() });
  for (const p of PAGES) {
    const out = render(p.body, p.file, { picture });
    let markdown = twin(p, files);
    if (p.api) {
      const list = api(p.api);
      out.html = out.html.replace("<!-- api -->", () => list.html);
      out.headings.push(...list.headings);
      markdown = markdown.replace("<!-- api -->", () => plainRoutes(p.api));
    }
    if (p.slug === "api") {
      const groups = PAGES.filter((g) => g.api);
      const all = groups.map((g) => `<h2 id="${g.slug.slice(4)}"><a href="${g.path}">${esc(g.name)}</a></h2><p>${esc(g.about)}</p><div class="table"><table aria-label="${esc(g.name)}"><thead><tr><th>To</th><th>Ask</th></tr></thead><tbody>${routesOf(g.api).map((r) => `<tr><td data-name="To"><a href="${g.path}#${r.id}">${esc(r.title)}</a></td><td data-name="Ask"><code>${r.method} ${esc(r.path)}</code></td></tr>`).join("")}</tbody></table></div>`).join("");
      out.html = out.html.replace("<!-- routes -->", () => all);
      out.headings.push(...groups.map((g) => ({ id: g.slug.slice(4), text: g.name, level: 2 })));
      markdown = markdown.replace("<!-- routes -->", () => groups.map((g) => `## [${g.name}](${SITE}${g.path.slice(0, -1)}.md)\n\n${g.about}\n\n${routesOf(g.api).map((r) => `- ${r.title}: \`${r.method} ${r.path}\``).join("\n")}`).join("\n\n"));
    }
    out.html = noComments(out.html);
    write(`${p.path.slice(0, -1)}.md`, markdown);
    whole.push(markdown);
    add(p.path, { title: p.api ? `${p.name}, API reference` : p.name, about: p.about, kind: "docs-page", markdown: `${p.path.slice(0, -1)}.md`, body: docs({ page: p, ...out, inline: inline(p.file) }) });
    // For search: one entry for the page and one for each part of it.
    const parts = out.html.replace(/<div class="sample">[\s\S]*?<\/div><\/section>(?=<section class="route|<h2|$)/g, "").replace(/<div class="table index-of">[\s\S]*?<\/div>/, "").split(/(?=<h[23] id=")/);
    parts.forEach((text, n) => {
      const id = text.match(/^<h[23] id="([^"]+)"/)?.[1], heading = out.headings.find((h) => h.id === id);
      const words = plain(text.replace(/<a class="here"[\s\S]*?<\/a>/g, "").replace(/^<h\d[\s\S]*?<\/h\d>/, "").replace(/<svg[\s\S]*?<\/svg>/g, ""));
      index.push([p.path + (n ? `#${id}` : ""), p.name, n ? heading?.text ?? "" : "", words.slice(0, 700), n ? "" : [p.meta.also, p.about].filter(Boolean).join(" ")]);
    });
  }
  const privacy = render(read("pages/privacy.md"), "site/pages/privacy.md", { picture });
  add("/privacy/", { title: "Privacy", about: "This site has no tracking, no cookies and nothing from any other site.", kind: "plain-page", body: `<div class="wrap"><article class="prose">${privacy.html}</article></div>` });
  add("/404.html", { title: "Page not found", about: "There is no page at this address.", kind: "plain-page lost", robots: "noindex", body: `<div class="wrap"><article class="prose"><h1>Page not found</h1><p>There is no page at this address. It may have moved.</p><p class="go"><a class="pill black" href="/docs/">Go to the docs</a><a class="pill" href="/">Go to the front page</a></p></article></div>` });

  names["search.json"] = files.keep("search.json", JSON.stringify({ same: SAME, pages: index }));
  names["site.js"] = files.keep("site.js", read("client/site.js").replace("__SEARCH__", names["search.json"]));
  for (const { path, ...options } of pages) write(path.endsWith("/") ? `${path}index.html` : path, shell({ path, asset, ...options }));

  // An address that is gone sends people on. A page and not a rule of the front door, so that it works on any host.
  for (const [old, { to }] of Object.entries(MOVED)) {
    const now = PAGES.find((p) => p.file === to)?.path;
    if (!now) throw new Error(`docs/${old} is said to have moved to ${to}, and there is no such page`);
    write(`docs/${old}/index.html`, `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>This page has moved</title><meta http-equiv="refresh" content="0; url=${now}"><link rel="canonical" href="${SITE}${now}"></head><body><p>This page has moved to <a href="${now}">${SITE}${now}</a>.</p></body></html>`);
  }

  const listed = pages.filter((p) => !p.robots);
  write("sitemap.xml", `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${listed.map((p) => `<url><loc>${SITE}${p.path}</loc></url>`).join("\n")}\n</urlset>\n`);
  write("robots.txt", `User-agent: *\nAllow: /\n\nSitemap: ${SITE}/sitemap.xml\n`);
  // For programs that read: a list of the pages as Markdown, and all of them in one file. See llmstxt.org.
  write("llms.txt", `# Harbor\n\n> Open source club management: members, families, memberships, billing and the schedule. It is new and not ready to run a club yet.\n\nEverything below in one file: ${SITE}/llms-full.txt\nThe API as OpenAPI: ${SITE}/openapi.json\n${MENU.flatMap((a) => a.sections).map(({ name, pages }) => `\n## ${name}\n\n${pages.map((p) => `- [${p.name}](${SITE}${p.path.slice(0, -1)}.md): ${p.about}`).join("\n")}\n`).join("")}`);
  write("llms-full.txt", whole.join("\n\n---\n\n"));
  return { dist, pages: pages.map((p) => p.path) };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!existsSync(join(HERE, "node_modules"))) throw new Error("Run npm ci first.");
  const { dist, pages } = build();
  console.log(`${pages.length} pages in ${dist}`);
  for (const { folder, missing } of WAITING) console.log(`${process.env.GITHUB_ACTIONS ? "::warning::" : ""}${folder} is left out of the site until it is whole: ${missing.join(", ")}`);
}
