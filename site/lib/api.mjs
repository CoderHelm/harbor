/** The API reference, from the description the program writes about itself. */
import { esc, slug } from "./html.mjs";

const words = (text = "") => esc(text).replace(/`([^`]+)`/g, "<code>$1</code>").replace(/\n/g, " ");
const nameOf = (ref) => ref.split("/").pop();
const shape = (name) => `<a href="#shape-${slug(name)}">${esc(name)}</a>`;

function kind(s = {}) {
  if (s.$ref) return shape(nameOf(s.$ref));
  const several = s.oneOf ?? s.anyOf ?? s.allOf;
  if (several) return several.map(kind).filter((k) => k !== "null").join(" or ") + (several.some((x) => x.type === "null") ? ", or nothing" : "");
  const types = [s.type].flat().filter(Boolean), nothing = types.includes("null") ? ", or nothing" : "";
  const main = types.find((t) => t !== "null");
  if (s.enum) return s.enum.map((v) => `<code>${esc(v)}</code>`).join(", ") + nothing;
  if (main === "array") return `list of ${s.prefixItems ? s.prefixItems.map(kind).join(" and ") : kind(s.items)}${nothing}`;
  if (main === "object" && s.additionalProperties) return `names to ${kind(s.additionalProperties)}${nothing}`;
  const plain = { string: "text", integer: "whole number", number: "number", boolean: "true or false", object: "object" }[main] ?? "anything";
  return ({ uuid: "id", date: "date", "date-time": "time" }[s.format] ?? plain) + nothing;
}

const table = (label, head, rows) => `<div class="table"><table aria-label="${esc(label)}"><thead><tr>${head.map((h) => `<th>${h}</th>`).join("")}</tr></thead><tbody>${rows.map((r) => `<tr>${r.map((c, n) => `<td data-name="${head[n]}">${c}</td>`).join("")}</tr>`).join("")}</tbody></table></div>`;

export function api(spec) {
  const groups = new Map(), headings = [];
  for (const [path, methods] of Object.entries(spec.paths)) for (const [method, op] of Object.entries(methods)) {
    const tag = op.tags?.[0] ?? "Other";
    groups.set(tag, [...(groups.get(tag) ?? []), { path, method: method.toUpperCase(), op }]);
  }
  let html = "";
  for (const [tag, list] of groups) {
    const id = slug(tag);
    headings.push({ id, text: tag, level: 2 });
    html += `<h2 id="${id}">${esc(tag)}</h2>`;
    for (const { path, method, op } of list) {
      const own = "route-" + slug(op.operationId ?? `${method} ${path}`);
      headings.push({ id: own, text: `${method} ${path}`, level: 3, quiet: true });
      html += `<section class="route"><h3 id="${own}"><span class="method ${method.toLowerCase()}">${method}</span> <code>${esc(path).replace(/\//g, "/<wbr>")}</code></h3>`;
      const about = [op.summary, op.description].filter(Boolean).join(" ");
      if (about) html += `<p>${words(about)}</p>`;
      if (op.parameters?.some((p) => p.in !== "path" || p.description)) html += table(`What ${method} ${path} takes`, ["Name", "Where", "What"], op.parameters.map((p) => [`<code>${esc(p.name)}</code>${p.required ? "" : ' <span class="may">optional</span>'}`, p.in, `${kind(p.schema)}${p.description ? `. ${words(p.description)}` : ""}`]));
      const body = Object.values(op.requestBody?.content ?? {})[0]?.schema;
      const answers = Object.entries(op.responses).map(([status, r]) => {
        const s = Object.values(r.content ?? {})[0]?.schema;
        const [type] = Object.keys(r.content ?? {});
        return `<code>${status}</code>${s ? ` ${/json/.test(type) ? kind(s) : "a file"}` : r.description ? ` ${words(r.description)}` : ""}`;
      });
      html += `<p class="io">${body ? `Send ${kind(body)}. ` : ""}Answers ${answers.join(", ")}.</p></section>`;
    }
  }
  headings.push({ id: "shapes", text: "Shapes", level: 2 });
  html += `<h2 id="shapes">Shapes</h2><p>What is sent and answered. A field without <span class="may">optional</span> is always there.</p>`;
  for (const [name, s] of Object.entries(spec.components.schemas).sort()) {
    const id = `shape-${slug(name)}`;
    headings.push({ id, text: name, level: 3, quiet: true });
    html += `<h3 id="${id}">${esc(name)}</h3>${s.description ? `<p>${words(s.description)}</p>` : ""}`;
    const fields = Object.entries(s.properties ?? {});
    html += fields.length ? table(name, ["Field", "What"], fields.map(([f, v]) => [`<code>${esc(f)}</code>${s.required?.includes(f) ? "" : ' <span class="may">optional</span>'}`, `${kind(v)}${v.description ? `. ${words(v.description)}` : ""}`])) : `<p>${kind(s)}</p>`;
  }
  return { html, headings };
}

/** The routes as a plain list, for the Markdown version of the page. */
export const routes = (spec) => Object.entries(spec.paths).flatMap(([path, methods]) => Object.entries(methods).map(([method, op]) => `- \`${method.toUpperCase()} ${path}\`${op.summary || op.description ? `: ${(op.summary ?? op.description).replace(/\n/g, " ")}` : ""}`)).join("\n");
