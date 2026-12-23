/** Turns the repository's Markdown into the site's pages: links, headings, notes, steps, tabs, pictures, drawings and code. */
import { existsSync } from "node:fs";
import { join, posix } from "node:path";
import MarkdownIt from "markdown-it";
import { REPO, SITE } from "../config.mjs";
import { DRAWINGS } from "../drawings.mjs";
import { inline } from "./draw.mjs";
import { esc, noComments, plain, slug } from "./html.mjs";
import { instead, PAGES, ROOT } from "./pages.mjs";

const byFile = new Map(PAGES.filter((p) => !p.api).map((p) => [p.file, p]));
for (const [gone, now] of instead) if (byFile.has(now)) byFile.set(gone, byFile.get(now));

const WORDS = {
  js: "async|await|break|case|catch|class|const|default|else|export|extends|false|finally|for|from|function|if|import|in|let|new|null|of|return|switch|throw|true|try|type|typeof|undefined|while",
  python: "and|as|def|del|elif|else|except|False|for|from|if|import|in|is|lambda|None|not|or|raise|return|True|try|while|with",
  rust: "as|async|await|const|else|enum|false|fn|for|if|impl|in|let|loop|match|mod|mut|pub|return|self|struct|true|type|use|where|while",
  sql: "AND|AS|BY|COMMIT|CREATE|DELETE|FROM|GROUP|INSERT|INTO|JOIN|LIMIT|NOT|NULL|ON|OR|ORDER|SELECT|SET|TABLE|UPDATE|VALUES|WHERE",
};
for (const l of ["ts", "jsx", "tsx", "javascript", "typescript"]) WORDS[l] = WORDS.js;
/** Just enough to tell a comment from a command and a name from a value. */
function paint(code, lang) {
  const comment = { sh: "(?<=^|\\s)#[^\\n]*", bash: "(?<=^|\\s)#[^\\n]*", yaml: "(?<=^|\\s)#[^\\n]*", python: "#[^\\n]*", sql: "--[^\\n]*" }[lang] ?? (WORDS[lang] ? "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/" : null);
  if (!comment && lang !== "json" && lang !== "html") return esc(code);
  const rule = new RegExp(`(?<c>${comment ?? (lang === "html" ? "<!--[\\s\\S]*?-->" : "(?!)")})|(?<s>"(?:[^"\\\\\\n]|\\\\.)*"|'(?:[^'\\\\\\n]|\\\\.)*'|\`(?:[^\`\\\\]|\\\\.)*\`)|(?<k>${WORDS[lang] ? `\\b(?:${WORDS[lang]})\\b` : "(?!)"})`, "gm");
  let out = "", at = 0;
  for (const m of code.matchAll(rule)) {
    const kind = m.groups.c ? "c" : m.groups.s ? (lang === "json" && /^\s*:/.test(code.slice(m.index + m[0].length)) ? "k" : "s") : "k";
    out += `${esc(code.slice(at, m.index))}<span class="${kind}">${esc(m[0])}</span>`;
    at = m.index + m[0].length;
  }
  return out + esc(code.slice(at));
}
/** `title="file.ts"` after the language names a block. Blocks in a row with `tab="Node.js"` become tabs. */
const said = (info, key) => info.match(new RegExp(`${key}="([^"]+)"`))?.[1];
export const codeBlock = (code, info = "") => {
  const lang = info.split(/[\s{]/)[0], title = said(info, "title");
  return `<div class="code" data-copy>${title ? `<p class="named">${esc(title)}</p>` : ""}<pre tabindex="0"><code>${paint(code.trimEnd(), lang)}</code></pre></div>`;
};

/** A drawing. The Markdown names its files for GitHub, and the site draws it in the page. The words for it are in the Markdown only. */
const DRAWING = /<picture>(?:(?!<\/picture>)[\s\S])*?<img alt="([^"]+)" src="([^"]*\/drawings\/([\w-]+)-wide-light\.svg)">\s*<\/picture>/g;
const drawings = (html, file) => html.replace(DRAWING, (_, says, src, name) => {
  if (!DRAWINGS[name]) throw new Error(`${file} shows the drawing ${name}, and site/drawings.mjs has none of that name`);
  return inline(DRAWINGS[name], plain(says));
});

/** Where a link in a file leads: a page of the site if there is one, or else the file on GitHub. */
function address(file, href, page = (p) => p.path) {
  if (/^(https?:|mailto:|\/)/.test(href)) return href;
  const [path, hash] = href.split("#"), end = hash ? `#${hash}` : "";
  if (!path) return href;
  const target = posix.normalize(posix.join(posix.dirname(file), decodeURI(path))).replace(/\/$/, "");
  const known = byFile.get(target) ?? byFile.get(`${target}/README.md`);
  if (known) return page(known) + end;
  if (!existsSync(join(ROOT, target))) throw new Error(`${file} links to ${href}, and there is no such file`);
  return `${REPO}/blob/main/${target}${end}`;
}

const NOTES = { NOTE: "Note", TIP: "Tip", IMPORTANT: "Important", WARNING: "Warning", CAUTION: "Warning" };

export function page(source, file, { picture }) {
  const md = new MarkdownIt({ html: true, linkify: false });
  const headings = [];
  let title = "", tables = 0, sets = 0;

  md.renderer.rules.fence = (tokens, n) => {
    const { info, content } = tokens[n];
    if (info.trim() === "mermaid") throw new Error(`${file} has a diagram in mermaid. Drawings are made in site/drawings.mjs`);
    const tab = said(info, "tab"), block = codeBlock(content, info);
    if (!tab) return block;
    const beside = (t) => t?.type === "fence" && said(t.info, "tab");
    if (!beside(tokens[n - 1])) sets++;
    return `${beside(tokens[n - 1]) ? "" : `<div class="tabs" data-tabs="${sets}">`}<section data-tab="${esc(tab)}"><p class="tab-name">${esc(tab)}</p>${block}</section>${beside(tokens[n + 1]) ? "" : "</div>"}`;
  };
  md.renderer.rules.code_block = (tokens, n) => codeBlock(tokens[n].content, "");
  // A short name or option stays in one piece at the end of a line.
  md.renderer.rules.code_inline = (tokens, n) => { const text = tokens[n].content; return `<code${/^\S{1,32}$/.test(text) ? ' class="whole"' : ""}>${esc(text)}</code>`; };
  md.renderer.rules.image = (tokens, n) => picture(join(ROOT, posix.dirname(file), tokens[n].attrGet("src")), tokens[n].content);

  const tokens = md.parse(source, {});
  let heads = [], cell = 0, inBody = false;
  for (const [n, t] of tokens.entries()) {
    const next = tokens[n + 1];
    if (t.type === "heading_open") {
      const text = plain(md.renderer.render(next.children, md.options, {}));
      if (t.tag === "h1") {
        // The spec's pages are numbered for reading in a folder. The site has a menu.
        next.children[0].content = next.children[0].content.replace(/^\d+\. /, "");
        title = text.replace(/^\d+\. /, "");
      } else {
        let id = slug(text);
        for (let k = 1; headings.some((h) => h.id === id); k++) id = `${slug(text)}-${k}`;
        t.attrSet("id", id);
        headings.push({ id, text, level: Number(t.tag[1]) });
      }
    }
    // On a phone each row becomes a small list, so each cell carries the name of its column.
    if (t.type === "table_open") { heads = []; inBody = false; }
    if (t.type === "tbody_open") inBody = true;
    if (t.type === "tr_open") cell = 0;
    if (t.type === "th_open") heads.push(plain(md.renderer.render(next.children, md.options, {})));
    if (t.type === "td_open" && inBody) { const name = heads[cell++]; if (name) t.attrSet("data-name", name);
      // A time or a short number stays on one line, and an empty cell is one to write in once the page is printed.
      if (next.content.length < 10) t.attrSet("class", next.content.trim() ? "short" : "blank"); }
    if (t.type === "inline" && tokens[n - 2]?.type === "list_item_open" && /^\[[ xX]\] /.test(t.content)) {
      tokens[n - 2].attrJoin("class", "box");
      t.children[0].content = t.children[0].content.replace(/^\[[ xX]\] /, "");
    }
    if (t.type === "blockquote_open" && next.type === "paragraph_open") {
      const inside = tokens[n + 2], kind = inside.content.match(/^\[!(\w+)\]/)?.[1];
      if (NOTES[kind]) {
        t.attrSet("class", NOTES[kind] === "Warning" ? "note warning" : "note");
        inside.children = inside.children.slice(inside.children.findIndex((c) => c.type === "softbreak") + 1 || inside.children.length);
        const name = NOTES[kind];
        next.attrSet("data-note", name);
      }
    }
    for (const c of t.children ?? []) if (c.type === "link_open") c.attrSet("href", address(file, c.attrGet("href")));
  }
  md.renderer.rules.table_open = () => `<div class="table"><table aria-label="Table ${++tables}">`;
  md.renderer.rules.table_close = () => "</table></div>";
  let html = drawings(md.renderer.render(tokens, md.options, {}), file);
  html = html.replace(/<p data-note="(\w+)">/g, '<p><strong class="kind">$1.</strong> ');
  // A link at each heading, for sending somebody to it.
  html = html.replace(/<(h[2-4]) id="([^"]+)">([\s\S]*?)<\/\1>/g, (_, h, id, text) => `<${h} id="${id}">${text}<a class="here" href="#${id}" aria-label="Link to ${esc(plain(text))}">#</a></${h}>`);
  html = html.replace(/<th><\/th>/g, "<td></td>"); // a heading with nothing in it is no heading
  html = html.replace(/<p>(<figure>[\s\S]*?<\/figure>)<\/p>/g, "$1");
  return { html, title, headings };
}

/** The same page as Markdown, with addresses that work from anywhere. */
export function twin({ file, body }, { file: keep }) {
  const at = (p) => `${SITE}${p.path.slice(0, -1)}.md`;
  const text = body.replace(DRAWING, (_, says, src) => `![${says}](${src})`).replace(/(`+)[\s\S]*?[^`]\1(?!`)|(!?)\[([^\]]*)\]\(([^)\s]+)\)/g, (all, code, bang, text, href) => {
    if (code) return all;
    if (bang) return `![${text}](${SITE}${keep(join(ROOT, posix.dirname(file), href)).url})`;
    return `[${text}](${address(file, href, at)})`;
  });
  // The build puts the routes at these markers, so they stay.
  return text.split(/(<!-- (?:api|routes) -->)/).map((t, n) => (n % 2 ? t : noComments(t))).join("").trim() + "\n";
}
