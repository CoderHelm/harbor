/** Turns the repository's Markdown into the site's pages: links, headings, notes, steps, tabs, pictures, diagrams and code. */
import { existsSync } from "node:fs";
import { join, posix } from "node:path";
import MarkdownIt from "markdown-it";
import { renderMermaidSVG } from "beautiful-mermaid";
import { REPO, SITE } from "../config.mjs";
import { esc, noComments, plain, slug } from "./html.mjs";
import { PAGES, ROOT } from "./pages.mjs";

const byFile = new Map(PAGES.map((p) => [p.file, p]));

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

/** A plan over weeks: a name and a bar on each row, so that it can be read at any width. */
function weeks(code, count) {
  const DAY = 864e5, rows = [], ends = new Map();
  for (const line of code.split("\n").map((l) => l.trim()).filter(Boolean).slice(1)) {
    if (/^(dateFormat|axisFormat|title|tickInterval)\b/.test(line)) continue;
    if (line.startsWith("section ")) { rows.push({ section: line.slice(8) }); continue; }
    const at = line.lastIndexOf(":"), rest = line.slice(at + 1).split(",").map((x) => x.trim());
    const kind = /^(active|crit|done)$/.test(rest[0]) ? rest.shift() : "", length = rest.pop().match(/^(\d+)([dw])$/), start = rest.pop();
    const from = start.startsWith("after ") ? ends.get(start.slice(6)) : Date.parse(`${start}T00:00:00Z`);
    if (at < 0 || !length || !Number.isFinite(from)) throw new Error(`This line of a plan cannot be drawn: ${line}`);
    const to = from + length[1] * (length[2] === "w" ? 7 : 1) * DAY;
    if (rest[0]) ends.set(rest[0], to);
    rows.push({ name: line.slice(0, at).trim(), kind, from, to });
  }
  const bars = rows.filter((r) => r.name), first = Math.min(...bars.map((r) => r.from)), total = Math.ceil((Math.max(...bars.map((r) => r.to)) - first) / DAY / 7);
  const place = (t) => Math.round(((t - first) / DAY / 7 / total) * 1e4) / 10;
  const when = (r) => { const a = Math.floor((r.from - first) / DAY / 7) + 1, b = Math.ceil((r.to - first) / DAY / 7); return a === b ? `week ${a}` : `weeks ${a} to ${b}`; };
  const row = (r) => r.section ? `<p class="weeks-part">${esc(r.section)}</p>`
    : `<p class="weeks-row"><span>${esc(r.name)}</span><svg viewBox="0 0 1000 10" preserveAspectRatio="none" role="img" aria-label="${when(r)}"><rect width="1000" height="10"/><rect class="${r.kind || "plain"}" x="${place(r.from)}" width="${Math.max(12, place(r.to) - place(r.from))}" height="10"/></svg></p>`;
  return `<div class="weeks" role="group" aria-label="Plan ${count}, in weeks"><p class="weeks-row weeks-top" aria-hidden="true"><span>Week</span><span>${Array.from({ length: total }, (_, i) => `<i>${i + 1}</i>`).join("")}</span></p>${rows.map(row).join("")}</div>`;
}

/** Drawn while building, top to bottom so that it fits a phone, with the page's own colors and no script. */
function diagram(code, count) {
  if (/^\s*gantt\b/.test(code)) return weeks(code.trim(), count);
  let svg = renderMermaidSVG(code.replace(/^flowchart \w+/, "flowchart TD"));
  const [, w, h] = svg.match(/viewBox="0 0 ([\d.]+) ([\d.]+)"/);
  svg = svg.replace(/<style>[\s\S]*?<\/style>/, "").replace(/^<svg[^>]*>/, `<svg viewBox="0 0 ${w} ${h}" width="${Math.ceil(w)}" height="${Math.ceil(h)}" role="img" aria-label="Diagram. The text around it says the same.">`)
    .replace(/ style="[^"]*"/g, "").replace(/arrowhead/g, `tip-${count}`);
  return `<div class="diagram" tabindex="0" role="region" aria-label="Diagram ${count}">${svg}</div>`;
}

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
  let title = "", diagrams = 0, tables = 0, sets = 0;

  md.renderer.rules.fence = (tokens, n) => {
    const { info, content } = tokens[n];
    if (info.trim() === "mermaid") return diagram(content, ++diagrams);
    const tab = said(info, "tab"), block = codeBlock(content, info);
    if (!tab) return block;
    const beside = (t) => t?.type === "fence" && said(t.info, "tab");
    if (!beside(tokens[n - 1])) sets++;
    return `${beside(tokens[n - 1]) ? "" : `<div class="tabs" data-tabs="${sets}">`}<section data-tab="${esc(tab)}"><p class="tab-name">${esc(tab)}</p>${block}</section>${beside(tokens[n + 1]) ? "" : "</div>"}`;
  };
  md.renderer.rules.code_block = (tokens, n) => codeBlock(tokens[n].content, "");
  // A short name or option stays in one piece at the end of a line.
  md.renderer.rules.code_inline = (tokens, n) => { const text = tokens[n].content; return `<code${/^\S{1,22}$/.test(text) ? ' class="whole"' : ""}>${esc(text)}</code>`; };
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
  let html = md.renderer.render(tokens, md.options, {});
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
  const text = body.replace(/(`+)[\s\S]*?[^`]\1(?!`)|(!?)\[([^\]]*)\]\(([^)\s]+)\)/g, (all, code, bang, text, href) => {
    if (code) return all;
    if (bang) return `![${text}](${SITE}${keep(join(ROOT, posix.dirname(file), href)).url})`;
    return `[${text}](${address(file, href, at)})`;
  });
  // The build puts the routes at this one marker, so it stays.
  return text.split("<!-- api -->").map(noComments).join("<!-- api -->").trim() + "\n";
}

/** The part of a page between two markers, such as the short status that other pages show. */
export function part(source, name) {
  const found = source.match(new RegExp(`<!-- ${name} -->\\n([\\s\\S]*?)\\n<!-- /${name} -->`));
  if (!found) throw new Error(`There is no part called ${name}`);
  return found[1];
}
