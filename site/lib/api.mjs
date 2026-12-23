/**
 * The API reference, a page for each thing one wants to do. The words and fields come from the description the program
 * writes about itself, what a route asks of its caller from the table its tests use, and the examples from a run
 * against Harbor with the invented clubs in it: `node record/api.mjs`.
 */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { groupOf } from "../config.mjs";
import { esc, slug } from "./html.mjs";
import { codeBlock } from "./markdown.mjs";
import { ROOT, SPEC as spec } from "./pages.mjs";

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


const at = join(ROOT, "site/record/examples.json"), EXAMPLES = existsSync(at) ? JSON.parse(readFileSync(at, "utf8")) : {};

/** What each route asks of its caller, from crates/harbor-server/tests/routes. */
const ASKS = new Map();
const table_of_routes = join(ROOT, "crates/harbor-server/tests/routes");
for (const file of readdirSync(table_of_routes)) for (const [, id, rest] of readFileSync(join(table_of_routes, file), "utf8").matchAll(/^\s*\(\s*"(\w+)",\s*(.*)$/gm)) {
  const upTo = rest.split(/,\s*(?:json!|none|NOBODY|query|\{)/)[0], names = [...upTo.matchAll(/"([a-z_]+\.[a-z_]+)"/g)].map((m) => `<a href="/docs/developers/keys-and-rules/#permissions"><code>${m[1]}</code></a>`);
  ASKS.set(id, { names, all: /Both\(/.test(upTo), person: /^person\(/.test(upTo), open: /^Nothing/.test(upTo), signedIn: /^(SignedIn|AnyRole)/.test(upTo) });
}
const asks = (id) => {
  const a = ASKS.get(id);
  if (!a) return "";
  const what = a.names.length ? `Asks for ${a.names.join(a.all ? " and " : " or ")}.` : a.open ? "Anybody can ask, without a key." : a.signedIn ? "Any person or key." : "";
  return `${what}${a.person ? " Only for a person who is signed in, and never for a key." : ""}`;
};

/** `readScheduledSession` becomes "Read scheduled session". */
export const titleOf = (id) => { const t = id.replace(/([A-Z])/g, " $1").toLowerCase(); return t[0].toUpperCase() + t.slice(1); };
export const routesOf = (tags) => tags.flatMap((tag) => Object.entries(spec.paths).flatMap(([path, methods]) => Object.entries(methods).filter(([, op]) => groupOf(path, op.tags?.[0]) === tag).map(([method, op]) => ({ path, method: method.toUpperCase(), op, id: op.operationId, title: titleOf(op.operationId) }))));
const plainShape = (s = {}) => (s.$ref ? spec.components.schemas[nameOf(s.$ref)] : s);

/** A value that fits a field, for a route nobody has recorded yet. */
function madeUp(s = {}, deep = 0, name = "") {
  const it = plainShape(s), type = [it.type].flat().find((t) => t !== "null");
  if (it.oneOf || it.anyOf) return madeUp((it.oneOf ?? it.anyOf).find((x) => x.type !== "null"), deep, name);
  if (it.allOf) return Object.assign({}, ...it.allOf.map((x) => madeUp(x, deep, name)));
  if (it.enum) return it.enum[0];
  if (type === "array") return deep > 2 ? [] : [madeUp(it.items, deep + 1, name.replace(/s$/, ""))];
  if (it.properties) return Object.fromEntries(Object.entries(it.properties).filter(([k]) => it.required?.includes(k)).map(([k, v]) => [k, madeUp(v, deep + 1, k)]));
  return { uuid: `{${name.replace(/_id$/, "") || "id"}}`, date: "2030-01-15", "date-time": "2030-01-15T14:00:00Z" }[it.format] ?? { integer: 1, number: 1, boolean: true, object: {} }[type] ?? "...";
}

/** The same request in three languages. `{person}` in an address or a body is an id one has read before. */
function samples({ method, path, body, version, key, file }) {
  const upper = (n) => n.replace(/([A-Z])/g, "_$1").toUpperCase(), names = (t, to) => t.replace(/\{(\w+)\}/g, (_, n) => to(upper(n)));
  const json = body === undefined ? null : JSON.stringify(body, null, 2);
  const curl = [`curl ${method === "GET" ? "" : `-X ${method} `}"$HARBOR${names(path, (n) => `$${n}`)}"`, `-H "X-Api-Key: $HARBOR_KEY"`];
  if (version) curl.push(`-H 'If-Match: "${version}"'`);
  if (key) curl.push(`-H "Idempotency-Key: $(uuidgen)"`);
  if (json) { curl.push(`-H "Content-Type: application/json"`); const has = /\{\w+\}/.test(json); curl.push(has ? `-d @- <<EOF\n${names(json, (n) => `$${n}`)}\nEOF` : `-d '${json.replace(/'/g, "'\\''")}'`); }
  if (file) curl.push(`-o ${file}`);
  const js = names(path, (n) => `\${${n}}`), jsBody = json && names(json, (n) => `\${${n}}`).replace(/"\$\{(\w+)\}"/g, "$1").replace(/^(\s*)"(\w+)":/gm, "$1$2:");
  const headers = [`"X-Api-Key": process.env.HARBOR_KEY`, version && `"If-Match": '"${version}"'`, key && `"Idempotency-Key": crypto.randomUUID()`, json && `"Content-Type": "application/json"`].filter(Boolean);
  const node = `const answer = await fetch(\`\${process.env.HARBOR}${js}\`, {\n${method === "GET" ? "" : `  method: "${method}",\n`}  headers: {\n    ${headers.join(",\n    ")},\n  },\n${json ? `  body: JSON.stringify(${jsBody.replace(/\n/g, "\n  ")}),\n` : ""}});\nconsole.log(${file ? "answer.status" : "await answer.json()"});`;
  const pyPath = names(path, (n) => `{${n}}`), value = (v, pad) => v === null ? "None" : v === true ? "True" : v === false ? "False" : Array.isArray(v) ? (v.length ? `[${v.map((x) => value(x, pad)).join(", ")}]` : "[]") : typeof v === "object" ? `{\n${Object.entries(v).map(([k, x]) => `${pad}    "${k}": ${value(x, `${pad}    `)},`).join("\n")}\n${pad}}` : typeof v === "string" ? (/^\{\w+\}$/.test(v) ? upper(v.slice(1, -1)) : JSON.stringify(v)) : String(v);
  const pyHeaders = [`"X-Api-Key": os.environ["HARBOR_KEY"]`, version && `"If-Match": '"${version}"'`, key && `"Idempotency-Key": str(uuid.uuid4())`].filter(Boolean);
  const python = `import os, ${key ? "uuid, " : ""}requests\n\nanswer = requests.${method.toLowerCase()}(\n    os.environ["HARBOR"] + ${/\{/.test(pyPath) ? "f" : ""}"${pyPath}",\n    headers={${pyHeaders.join(", ")}},\n${json ? `    json=${value(body, "    ")},\n` : ""})\nprint(${file ? "answer.status_code" : "answer.json()"})`;
  const block = (tab, code, lang) => `<section data-tab="${tab}"><p class="tab-name">${tab}</p>${codeBlock(code, lang)}</section>`;
  return { curl: curl.join(" \\\n  "), html: `<div class="tabs">${block("curl", curl.join(" \\\n  "), "sh")}${block("Node.js", node, "js")}${block("Python", python, "python")}</div>` };
}

/** What comes back in many routes, for where the code says nothing about it. */
const COMMON = {
  club_id: "The club. `GET /v1/clubs` lists them.", person_id: "The person. `GET /v1/people` finds them.", session_id: "The class on its day. `GET /v1/schedule` lists them.", activity_id: "What is taught. `GET /v1/schedule/setup` lists it.",
  instructor_id: "The coach.", space_id: "The room, court or pool.", membership_id: "The membership.", account_id: "The account that pays.", version: "Goes up with every change. Send it back in `If-Match` to change this.",
  currency: "Three letters, such as `USD`.", amount_minor: "In the smallest unit of the currency, such as cents.", total_minor: "In the smallest unit of the currency, such as cents.", starts_local: "Date and time as the clock at the club shows it.",
};
const field = (name, { description, ...s }, required) => { const says = description ?? COMMON[name]; return `<div><dt><code>${esc(name)}</code> <span class="kind">${required ? kind(s) : `${kind(s).replace(/,? or nothing$/, "")}, optional`}</span></dt>${says ? `<dd>${words(says)}</dd>` : ""}</div>`; };
const fieldsOf = (s) => { const it = plainShape(s); return Object.entries(it?.properties ?? {}).map(([n, v]) => field(n, v, it.required?.includes(n))).join(""); };
const list = (title, inside) => (inside ? `<h3 class="part">${title}</h3><dl class="fields">${inside}</dl>` : "");

function request({ path, method, op, id }) {
  const e = EXAMPLES[id], body = Object.values(op.requestBody?.content ?? {})[0]?.schema;
  if (e) return e;
  const query = (op.parameters ?? []).filter((p) => p.in === "query" && p.required).map((p) => `${p.name}=${madeUp(p.schema, 0, p.name)}`).join("&");
  return { method, path: path + (query && `?${query}`), body: body && madeUp(body), key: method !== "GET", version: /If-Match/.test(op.description ?? op.summary ?? "") ? 1 : null };
}

function route(r) {
  const { path, method, op, id, title } = r, e = EXAMPLES[id], asked = samples(request(r));
  const params = (where) => (op.parameters ?? []).filter((p) => p.in === where).map((p) => field(p.name, { ...p.schema, description: p.description }, p.required)).join("");
  const [type, content] = Object.entries(op.requestBody?.content ?? {})[0] ?? [], bodyFields = content ? fieldsOf(content.schema) : "";
  const answers = Object.entries(op.responses), good = answers.filter(([s]) => s < 400), bad = answers.filter(([s]) => s >= 400).map(([s]) => s);
  const says = good.map(([status, a]) => { const [t, c] = Object.entries(a.content ?? {})[0] ?? []; return `<code>${status}</code> ${c?.schema && /json/.test(t) ? `with ${kind(c.schema).replace(/^list of/, "a list of")}` : t ? "with a file" : "with nothing in it"}`; }).join(", or ");
  const about = [op.summary, op.description].filter(Boolean).join(" ");
  const answer = e && (e.answer === undefined ? "" : `<p class="tab-name">Answer, <code>${e.status}</code></p>${codeBlock(typeof e.answer === "string" ? e.answer : JSON.stringify(e.answer, null, 2), "json")}`);
  return `<section class="route"><div class="words"><h2 id="${id}">${esc(title)}<a class="here" href="#${id}" aria-label="Link to ${esc(title)}">#</a></h2>
<p class="address"><span class="method" data-is="${method}">${method}</span> <code>${esc(path).replace(/\//g, "/<wbr>")}</code></p>${about ? `<p>${words(about)}</p>` : ""}<p class="asks">${asks(id)}</p>
${list("In the address", params("path"))}${list("After the question mark", params("query"))}${bodyFields ? list("In the body", bodyFields) : content && !/json/.test(type) ? `<h3 class="part">In the body</h3><p>The file itself.</p>` : content ? `<h3 class="part">In the body</h3><p>${kind(content.schema)}</p>` : ""}
<p class="io">Answers ${says}.${bad.length ? ` It can refuse with ${bad.map((s) => `<a href="/docs/developers/errors/#${s}"><code>${s}</code></a>`).join(", ")}.` : ""}</p></div>
<div class="sample">${asked.html}${answer ?? ""}</div></section>`;
}

/** Every shape these routes send or answer, and what those are made of. */
function shapesOf(routes) {
  const all = new Set(), look = (x) => { if (!x || typeof x !== "object") return; if (typeof x.$ref === "string") { const n = nameOf(x.$ref); if (!all.has(n)) { all.add(n); look(spec.components.schemas[n]); } } Object.values(x).forEach(look); };
  routes.forEach(({ op }) => look(op));
  return [...all].sort();
}

export const indexOf = (routes, at = "") => `<div class="index-of"><ul>${routes.map((r) => `<li><a href="${at}#${r.id}"><span>${esc(r.title)}</span><code><b data-is="${r.method}">${r.method}</b> ${esc(r.path)}</code></a></li>`).join("")}</ul></div>`;

export function api(tags) {
  const routes = routesOf(tags), headings = routes.map((r) => ({ id: r.id, text: r.title, level: 2, address: `${r.method} ${r.path}` }));
  let html = `${indexOf(routes)}${routes.map(route).join("")}`;
  const names = shapesOf(routes);
  if (names.length) {
    headings.push({ id: "shapes", text: "Shapes", level: 2 });
    html += `<h2 id="shapes">Shapes</h2><p>What these routes send and answer, field by field. A field that is not marked optional is always there.</p>`;
    for (const name of names) {
      const s = spec.components.schemas[name], id = `shape-${slug(name)}`, fields = fieldsOf(s);
      headings.push({ id, text: name, level: 3, quiet: true });
      html += `<section class="shape"><h3 id="${id}">${esc(name)}</h3>${s.description ? `<p>${words(s.description)}</p>` : ""}${fields ? `<dl class="fields">${fields}</dl>` : `<p>${kind(s)}</p>`}</section>`;
    }
  }
  return { html, headings };
}

/** The same as Markdown, with the request in curl. */
export const plainRoutes = (tags) => routesOf(tags).map((r) => {
  const e = EXAMPLES[r.id];
  return `## ${r.title}\n\n\`${r.method} ${r.path}\`\n\n${[r.op.summary, r.op.description].filter(Boolean).join(" ").replace(/\n/g, " ")}\n\n${asks(r.id).replace(/<[^>]+>/g, "")}\n\n\`\`\`sh\n${samples(request(r)).curl}\n\`\`\`${e?.answer === undefined ? "" : `\n\nAnswer, ${e.status}:\n\n\`\`\`json\n${typeof e.answer === "string" ? e.answer : JSON.stringify(e.answer, null, 2)}\n\`\`\``}`;
}).join("\n\n");
/** Which routes have an example that was really asked. */
export const recorded = (id) => id in EXAMPLES;
