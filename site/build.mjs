/** Builds the whole site into dist/. Run it with `npm run build`. */
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { SITE } from "./config.mjs";
import { api, routes } from "./lib/api.mjs";
import { store } from "./lib/files.mjs";
import { esc, noComments, plain } from "./lib/html.mjs";
import { codeBlock, page as render, part, twin } from "./lib/markdown.mjs";
import { PAGES, SECTIONS, WAITING } from "./lib/pages.mjs";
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

  const statusText = readFileSync(join(REPO_ROOT, "docs/status.md"), "utf8");
  const inline = (text) => render(text, "docs/status.md", { picture }).html;
  const section = (name) => inline(statusText.split(`## ${name}\n`)[1].split("\n## ")[0].match(/(^- .*(\n|$))+/m)[0]);
  const short = inline(part(statusText, "short"));
  const status = { short, first: short.match(/<strong>.*?<\/strong>/)[0].replace(/<\/?strong>/g, ""), install: inline(part(statusText, "install")), works: section("Works"), missing: section("Being built, or still to come") };

  const pages = [], index = [], whole = [];
  const add = (path, options) => { pages.push({ path, ...options }); };
  add("/", { title: "Harbor: club software that belongs to your club", front: true, kind: "home-page", about: "Members, families, memberships and classes in one place. Open source, hosted by us or run in your own AWS account. Use it while your current system still decides, and switch when you are ready.", body: home({ photo, code: codeBlock }) });
  add("/docs/", { title: "Docs", about: "How to try Harbor, install it on AWS, move your club in and out, and use its API.", kind: "docs-page", body: docsHome({ status }) });
  for (const p of PAGES) {
    const out = render(p.body, p.file, { picture });
    let markdown = twin(p, files);
    if (p.slug === "api") {
      const text = readFileSync(join(REPO_ROOT, "web/openapi.json"), "utf8"), spec = JSON.parse(text), list = api(spec);
      write("openapi.json", text);
      out.html = out.html.replace("<!-- api -->", () => list.html);
      out.headings.push(...list.headings);
      markdown = markdown.replace("<!-- api -->", () => routes(spec));
    }
    out.html = noComments(out.html);
    write(`${p.path.slice(0, -1)}.md`, markdown);
    whole.push(markdown);
    add(p.path, { title: p.name, about: p.about, kind: "docs-page", markdown: `${p.path.slice(0, -1)}.md`, body: docs({ page: p, ...out }) });
    // For search: one entry for the page and one for each part of it.
    const parts = out.html.split(/(?=<h[23] id=")/);
    parts.forEach((text, n) => {
      const id = text.match(/^<h[23] id="([^"]+)"/)?.[1], heading = out.headings.find((h) => h.id === id);
      const words = plain(text.replace(/<a class="here"[\s\S]*?<\/a>/g, "").replace(/^<h\d[\s\S]*?<\/h\d>/, "").replace(/<svg[\s\S]*?<\/svg>/g, ""));
      index.push([p.path + (n ? `#${id}` : ""), p.name, n ? heading.text : "", words.slice(0, 700)]);
    });
  }
  const privacy = render(read("pages/privacy.md"), "site/pages/privacy.md", { picture });
  add("/privacy/", { title: "Privacy", about: "This site has no tracking, no cookies and nothing from any other site.", kind: "plain-page", body: `<div class="wrap"><article class="prose">${privacy.html}</article></div>` });
  add("/404.html", { title: "Page not found", about: "There is no page at this address.", kind: "plain-page lost", robots: "noindex", body: `<div class="wrap"><article class="prose"><h1>Page not found</h1><p>There is no page at this address. It may have moved.</p><p class="go"><a class="pill black" href="/docs/">Go to the docs</a><a class="pill" href="/">Go to the front page</a></p></article></div>` });

  names["search.json"] = files.keep("search.json", JSON.stringify(index));
  names["site.js"] = files.keep("site.js", read("client/site.js").replace("__SEARCH__", names["search.json"]));
  for (const { path, ...options } of pages) write(path.endsWith("/") ? `${path}index.html` : path, shell({ path, asset, ...options }));

  const listed = pages.filter((p) => !p.robots);
  write("sitemap.xml", `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${listed.map((p) => `<url><loc>${SITE}${p.path}</loc></url>`).join("\n")}\n</urlset>\n`);
  write("robots.txt", `User-agent: *\nAllow: /\n\nSitemap: ${SITE}/sitemap.xml\n`);
  // For programs that read: a list of the pages as Markdown, and all of them in one file. See llmstxt.org.
  const summary = plain(short);
  write("llms.txt", `# Harbor\n\n> Open source club management: members, families, memberships and money, in the club's own AWS account.\n\n${summary}\n\nEverything below in one file: ${SITE}/llms-full.txt\nThe API as OpenAPI: ${SITE}/openapi.json\n${SECTIONS.map(({ name, pages }) => `\n## ${name}\n\n${pages.map((p) => `- [${p.name}](${SITE}${p.path.slice(0, -1)}.md): ${p.building ? "Being built. " : ""}${p.about}`).join("\n")}\n`).join("")}`);
  write("llms-full.txt", whole.join("\n\n---\n\n"));
  return { dist, pages: pages.map((p) => p.path) };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!existsSync(join(HERE, "node_modules"))) throw new Error("Run npm ci first.");
  const { dist, pages } = build();
  console.log(`${pages.length} pages in ${dist}`);
  for (const { folder, missing } of WAITING) console.log(`${process.env.GITHUB_ACTIONS ? "::warning::" : ""}${folder} is left out of the site until it is whole: ${missing.join(", ")}`);
}
