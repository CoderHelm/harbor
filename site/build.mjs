/** Builds the whole site into dist/. Run it with `npm run build`. */
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { API, MOVED, SAME, SITE } from "./config.mjs";
import { moved, plainList, plainResource, plainRoute, resourceList, resourcePage, routePage, SPEC_TEXT } from "./lib/api.mjs";
import { rules } from "./lib/draw.mjs";
import { store } from "./lib/files.mjs";
import { esc, noComments, plain } from "./lib/html.mjs";
import { codeBlock } from "./lib/code.mjs";
import { page as render, twin } from "./lib/markdown.mjs";
import { MENU, PAGES, WAITING } from "./lib/pages.mjs";
import { home } from "./pages/home.mjs";
import { docs, docsHome, shell } from "./pages/shell.mjs";
import { BEFORE } from "./reference.mjs";

const HERE = dirname(fileURLToPath(import.meta.url)), REPO_ROOT = join(HERE, "..");
const read = (path) => readFileSync(join(HERE, path), "utf8");

export function build(dist = join(HERE, "dist")) {
  rmSync(dist, { recursive: true, force: true });
  const write = (path, text) => { const to = join(dist, path); mkdirSync(dirname(to), { recursive: true }); writeFileSync(to, text); };
  cpSync(join(HERE, "static"), dist, { recursive: true });

  const files = store(dist), { picture } = files, names = {};
  const asset = (name) => names[name];
  // fonts/README.md says where the typefaces come from and under which license.
  for (const f of ["inter.woff2", "jetbrains-mono.woff2"]) names[f] = files.keep(f, readFileSync(join(HERE, "fonts", f)));
  names["site.css"] = files.keep("site.css", ["base", "home", "docs"].map((f) => read(`styles/${f}.css`)).concat(rules()).join("\n").replace("INTER", asset("inter.woff2")).replace("MONO", asset("jetbrains-mono.woff2")));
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
    const out = p.route ? routePage(p.route) : p.api ? resourcePage(p.resource) : render(p.body, p.file, { picture });
    let markdown = p.route ? `${plainRoute(p.route)}\n` : p.api ? `${plainResource(p.resource)}\n` : twin(p, files);
    if (p.slug === "api") {
      out.html = out.html.replace("<!-- resources -->", resourceList);
      markdown = markdown.replace("<!-- resources -->", plainList);
    }
    out.html = noComments(out.html);
    write(`${p.path.slice(0, -1)}.md`, markdown);
    whole.push(markdown);
    add(p.path, { title: p.route ? `${p.name}, ${p.resource.name} API` : p.api || p.parts || p.slug === "api/errors" ? `${p.name}, API reference` : p.name, about: p.route ? `${p.about} ${p.route.method} ${p.route.path} in the Harbor API.` : p.api ? `${p.name} in the Harbor API: ${p.about}` : p.about, kind: p.api ? "docs-page reference" : "docs-page", markdown: `${p.path.slice(0, -1)}.md`, body: docs({ page: p, ...out, inline: inline(p.file) }) });
    if (p.api) {
      index.push([p.path, p.route ? p.resource.name : p.name, p.route ? p.name : "", p.route ? `${p.route.method} ${p.route.path}  ${p.about}` : p.about, p.route ? p.route.id.replace(/([A-Z])/g, " $1") : "api"]);
      continue;
    }
    // For search: one entry for the page and one for each part of it.
    const parts = out.html.split(/(?=<h[23] id=")/);
    parts.forEach((text, n) => {
      const id = text.match(/^<h[23] id="([^"]+)"/)?.[1], heading = out.headings.find((h) => h.id === id);
      const words = plain(text.replace(/<a class="here"[\s\S]*?<\/a>/g, "").replace(/^<h\d[\s\S]*?<\/h\d>/, "").replace(/<svg[\s\S]*?<\/svg>/g, "").replace(/<\/?(?:a|b|code|em|strong|wbr)\b[^>]*>/g, ""));
      index.push([p.path + (n ? `#${id}` : ""), p.name, n ? heading?.text ?? "" : "", words.slice(0, 700), n ? "" : [p.meta.also, p.about].filter(Boolean).join(" ")]);
    });
  }
  const privacy = render(read("pages/privacy.md"), "site/pages/privacy.md", { picture });
  add("/privacy/", { title: "Privacy", about: "This site has no tracking, no cookies and nothing from any other site.", kind: "plain-page", body: `<div class="wrap"><article class="prose">${privacy.html}</article></div>` });
  add("/404.html", { title: "Page not found", about: "There is no page at this address.", kind: "plain-page lost", robots: "noindex", body: `<div class="wrap"><article class="prose"><h1>Page not found</h1><p>There is no page at this address. It may have moved.</p><p class="go"><a class="button main" href="/docs/">Go to the docs</a><a class="button" href="/">Go to the front page</a></p></article></div>` });

  names["moved.json"] = files.keep("moved.json", JSON.stringify(moved()));
  names["search.json"] = files.keep("search.json", JSON.stringify({ same: SAME, pages: index }));
  names["site.js"] = files.keep("site.js", read("client/site.js").replace("__SEARCH__", names["search.json"]).replace("__MOVED__", names["moved.json"]));
  for (const { path, ...options } of pages) write(path.endsWith("/") ? `${path}index.html` : path, shell({ path, asset, ...options }));

  // An address that is gone sends people on. A page and not a rule of the front door, so that it works on any host.
  // A link to a part of it, such as `#addPerson`, needs the script. Without one it leads to the page.
  names["moved.js"] = files.keep("moved.js", read("client/moved.js").replace("__MOVED__", names["moved.json"]));
  const gone = [...Object.entries(MOVED).map(([old, { to, page }]) => [old, page ? PAGES.find((p) => p.slug === page) : to ? PAGES.find((p) => p.file === to) : { path: "/docs/" }]), ...Object.entries(BEFORE).map(([old, now]) => [`api/${old}`, PAGES.find((p) => p.slug === `api/${now}`)])];
  for (const [old, now] of gone) {
    if (!now) throw new Error(`docs/${old} is said to have moved, and the page it should lead to is not there`);
    // Where the parts of a file that was one page are now.
    const parts = MOVED[old]?.file === API.file ? ` data-parts="${esc(JSON.stringify(Object.fromEntries(PAGES.flatMap((p) => (p.parts ?? []).map((id) => [id, `${p.path}#${id}`])))))}"` : "";
    write(`docs/${old}/index.html`, `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>This page has moved</title><noscript><meta http-equiv="refresh" content="0; url=${now.path}"></noscript><link rel="canonical" href="${SITE}${now.path}"><script src="${asset("moved.js")}" data-to="${now.path}"${parts}></script></head><body><p>This page has moved to <a href="${now.path}">${SITE}${now.path}</a>.</p></body></html>`);
    if (MOVED[old]?.page || !MOVED[old]) cpSync(join(dist, `${now.path.slice(0, -1)}.md`), join(dist, `docs/${old}.md`));
  }

  const listed = pages.filter((p) => !p.robots);
  write("sitemap.xml", `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${listed.map((p) => `<url><loc>${SITE}${p.path}</loc></url>`).join("\n")}\n</urlset>\n`);
  write("robots.txt", `User-agent: *\nAllow: /\n\nSitemap: ${SITE}/sitemap.xml\n`);
  // For programs that read: a list of the pages as Markdown, and all of them in one file. See llmstxt.org.
  write("llms.txt", `# Harbor\n\n> Open source club management: members, families, memberships, billing and the schedule.\n\nEverything below in one file: ${SITE}/llms-full.txt\nThe API as OpenAPI: ${SITE}/openapi.json\n${MENU.flatMap((a) => a.sections.map((s) => ({ ...s, name: s.resources ? `API: ${s.name}` : s.name }))).map(({ name, pages }) => `\n## ${name}\n\n${pages.map((p) => `- [${p.name}](${SITE}${p.path.slice(0, -1)}.md): ${p.about}`).join("\n")}\n`).join("")}`);
  write("llms-full.txt", whole.join("\n\n---\n\n"));
  return { dist, pages: pages.map((p) => p.path) };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!existsSync(join(HERE, "node_modules"))) throw new Error("Run npm ci first.");
  const { dist, pages } = build();
  console.log(`${pages.length} pages in ${dist}`);
  for (const { folder, missing } of WAITING) console.log(`${process.env.GITHUB_ACTIONS ? "::warning::" : ""}${folder} is left out of the site until it is whole: ${missing.join(", ")}`);
}
