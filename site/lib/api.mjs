/**
 * The API reference: a page for each resource and for each route. The fields come from web/openapi.json, the order and the
 * titles from reference.mjs, what a route asks of its caller from the table its tests use, and the examples from a run
 * against Harbor with the invented clubs in it: `node record/api.mjs`.
 * `node lib/api.mjs` lists every field that nobody explains.
 */
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { AFTER, ALSO_SENT, FIELDS, PLACES, REFERENCE, SAMPLES } from "../reference.mjs";
import { esc, noTags, slug } from "./html.mjs";
import { codeBlock } from "./code.mjs";
import { samples } from "./samples.mjs";

const ROOT = join(import.meta.dirname, "../..");
const spec = JSON.parse(readFileSync(join(ROOT, "web/openapi.json"), "utf8"));
/** What no server of Harbor answers is not told either. */
const OPEN = readFileSync(join(ROOT, "crates/harbor-server/src/developer/open.rs"), "utf8"), listed = (name) => [...OPEN.match(new RegExp(`${name}: &\\[&str\\] =([^;]*);`))[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
const AWAY = listed("CLOSED"), CLOSED = AWAY.includes("/v1/me") ? [...AWAY, ...listed("WITH_MEMBERS")] : AWAY;
for (const path of Object.keys(spec.paths)) if (CLOSED.some((area) => path === area || path.startsWith(`${area}/`))) delete spec.paths[path];
export const SPEC_TEXT = JSON.stringify(spec, null, 2);
const SHAPES = spec.components.schemas;
const at = join(ROOT, "site/record/examples.json"), EXAMPLES = existsSync(at) ? JSON.parse(readFileSync(at, "utf8")) : {};

const words = (text = "") => esc(text).replace(/`([^`]+)`/g, "<code>$1</code>").replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, '<a href="$2">$1</a>').replace(/\n/g, " ");
const nameOf = (ref) => ref.split("/").pop();
/** `DELETE` is wide in a menu. */
const SHORT = { DELETE: "DEL" };
export const method = (m, small = false) => `<span class="method" data-is="${m}">${small ? SHORT[m] ?? m : m}</span>`;

/** What each route asks of its caller, from crates/harbor-server/tests/routes. */
const ASKS = new Map(), table = join(ROOT, "crates/harbor-server/tests/routes");
for (const file of readdirSync(table)) for (const [, id, rest] of readFileSync(join(table, file), "utf8").matchAll(/^\s*\(\s*"(\w+)",\s*(.*)$/gm)) {
  const upTo = rest.split(/,\s*(?:json!|none|NOBODY|query|\{)/)[0];
  ASKS.set(id, { names: [...upTo.matchAll(/"([a-z_]+\.[a-z_]+)"/g)].map((m) => m[1]), all: /Both\(/.test(upTo), person: /^person\(/.test(upTo), open: /^Nothing/.test(upTo), signedIn: /^(SignedIn|AnyRole)/.test(upTo) });
}
export const forPeople = (id) => Boolean(ASKS.get(id)?.person);

/** What a route asks for in place of a key of Harbor, from its `security` in the description: its header, the variable of the examples, and where one gets it. */
const OWN = { publishable_key: "HARBOR_APP_KEY", member: "MEMBER_TOKEN", machine: "MACHINE_KEY", pairing_code: "PAIRING_CODE", signing_link: "SIGNING_LINK", sender_signature: "SENDER_SIGNATURE" };
const ownWay = (op) => {
  const name = (op.security ?? []).flatMap((s) => Object.keys(s)).find((n) => OWN[n]), scheme = spec.components.securitySchemes?.[name];
  return scheme && { header: scheme.name ?? "Authorization", before: scheme.name ? "" : "Bearer ", env: OWN[name], about: scheme.name ? scheme.description : "The access token of the member, after `Bearer`." };
};

/** Every route by its operation, and the resources with theirs. A route nobody has placed gets a resource of its own, so that the site still builds. `npm test` says so. */
const BY_ID = new Map(Object.entries(spec.paths).flatMap(([path, methods]) => Object.entries(methods).map(([m, op]) => [op.operationId, { id: op.operationId, path, method: m.toUpperCase(), op }])));
export const operations = [...BY_ID.keys()];
const spoken = (id) => { const t = id.replace(/([A-Z])/g, " $1").toLowerCase(); return t[0].toUpperCase() + t.slice(1); };
const placed = new Set(REFERENCE.flatMap((p) => p.resources.flatMap((r) => r.routes.map(([id]) => id)))), left = operations.filter((id) => !placed.has(id));
export const PARTS = [...REFERENCE, ...(left.length ? [{ name: "Other", resources: [{ slug: "other", name: "Other routes", about: "Routes that are new in the API.", routes: left.map((id) => [id, spoken(id)]) }] }] : [])].map((part) => ({
  name: part.name,
  resources: part.resources.map((r) => {
    const resource = { ...r, part: part.name, path: `/docs/api/${r.slug}/` };
    resource.routes = r.routes.filter(([id]) => BY_ID.has(id)).map(([id, title, says]) => ({ ...BY_ID.get(id), title, says: says ?? summaryOf(BY_ID.get(id).op), resource, address: `${resource.path}${slug(title)}/` }));
    return resource;
  }).filter((r) => r.routes.length),
})).filter((part) => part.resources.length);
export const RESOURCES = PARTS.flatMap((p) => p.resources);
const ROUTES = RESOURCES.flatMap((r) => r.routes);
/** The summary without what the tables of the page say already. */
function summaryOf(op) { return (op.summary ?? "").replace(/\s*Needs `If-Match`[^.]*\./g, "").replace(/\n/g, " ").trim(); }
const needsKey = (op) => /Needs an `Idempotency-Key`/.test(op.description ?? "");

/** All fields of a shape with what it takes in from others. A part that may be missing as a whole has no field that must be there. */
function merged(s = {}) {
  if (s.$ref) return merged(SHAPES[nameOf(s.$ref)]);
  const own = { properties: { ...s.properties }, required: [...(s.required ?? [])], variants: [], description: s.description };
  for (const part of s.allOf ?? []) {
    const m = merged(part);
    Object.assign(own.properties, m.properties);
    own.required.push(...m.required);
    own.variants.push(...m.variants);
  }
  const several = (s.oneOf ?? s.anyOf ?? []).filter((x) => x.type !== "null");
  if (several.length === 1) { const m = merged(several[0]); Object.assign(own.properties, m.properties); if (s.oneOf.length === 1) own.required.push(...m.required); own.variants.push(...m.variants); }
  else own.variants.push(...several);
  return own;
}

/** `{ type, nullable, enum, inside, says }`: how a field is told in words, and the shape that is folded under it. */
function told(s = {}) {
  if (s.$ref) { const name = nameOf(s.$ref), it = told(SHAPES[name]); return { ...it, says: it.says ?? SHAPES[name].description, name }; }
  const several = s.oneOf ?? s.anyOf;
  if (several) {
    const real = several.filter((x) => x.type !== "null"), nullable = real.length < several.length;
    if (real.length === 1) { const it = told(real[0]); return { ...it, nullable: it.nullable || nullable, says: s.description ?? real[0].description ?? it.says }; }
    return { type: "object", nullable, inside: s, says: s.description };
  }
  if (s.allOf) return { type: "object", inside: s, says: s.description };
  const types = [s.type].flat().filter(Boolean), nullable = types.includes("null"), main = types.find((t) => t !== "null");
  const base = { nullable, says: s.description, enum: s.enum, value: s.default };
  if (main === "array") {
    if (s.prefixItems) return { ...base, type: `array of ${s.prefixItems.map((x) => told(x).type).join(" and ")}` };
    const of = told(s.items);
    return { ...base, type: of.type === "integer" && s.items?.format === "int32" && s.items.minimum === 0 && !s.properties ? "file" : `array of ${plural(of.type)}`, inside: of.inside, enum: of.enum, name: of.name };
  }
  if (main === "object" || s.properties) {
    if (s.additionalProperties) { const of = told(s.additionalProperties); return { ...base, type: `map of ${plural(of.type)}`, inside: of.inside }; }
    return { ...base, type: "object", inside: Object.keys(s.properties ?? {}).length ? s : undefined };
  }
  return { ...base, type: { uuid: "uuid", date: "date", "date-time": "date and time" }[s.format] ?? main ?? "any" };
}
const plural = (t) => ({ object: "objects", string: "strings", integer: "integers", uuid: "uuids", date: "dates", number: "numbers", boolean: "booleans" })[t] ?? t;

/** What an `{id}` is the id of: `/v1/membership-changes/{id}/undo` is about a membership change. */
const ONE = { people: "person", staff: "colleague", "household-people": "person's place in the household", "company-people": "person's place in the company", "instructor-away": "absence", content: "record", published: "published record", open: "session", cover: "cover request", enrolments: "enrollment", methods: "payment method", setups: "payment method setup", runs: "billing run", providers: "sign-in provider" };
const thingOf = (path) => { const last = path.match(/([a-z-]+)\/\{id\}/)?.[1]; return last && (ONE[last] ?? last.replace(/-/g, " ").replace(/ies$/, "y").replace(/(ss|sh|ch)es$/, "$1").replace(/s$/, "")); };
const said = (name, s, place, thing) => {
  const own = told(s).says;
  if (own) return own;
  return place ? PLACES[`${place}.${name}`]?.replace("{thing}", thing ?? "record") ?? (place === "query" ? FIELDS[name] : undefined) : FIELDS[name];
};

/** One field: its name, its type, whether it must be sent, what it means, what it can be, and what is in it. */
function field(name, s, { required, sends, place, thing, above }) {
  const it = told(s), says = said(name, s, place, thing), inside = it.inside && above.length < 5 && !above.includes(it.name ?? it.inside) ? fields(it.inside, { sends, above: [...above, it.name ?? it.inside] }) : "";
  const marks = `<span class="type">${esc(it.type)}${it.nullable && !sends ? " or null" : ""}</span>${sends ? (required ? '<span class="must">required</span>' : "") : required === false && !it.nullable ? '<span class="type">not always there</span>' : ""}`;
  const values = it.enum ? `<p class="values">${it.enum.length === 1 ? "Always" : "One of"} ${it.enum.filter((v) => v !== null).map((v) => `<code>${esc(v)}</code>`).join(" ")}</p>` : "";
  const start = it.value !== undefined && it.value !== "" && !(Array.isArray(it.value) && !it.value.length) && it.value !== null ? `<p class="values">Default <code>${esc(it.value)}</code></p>` : "";
  return `<div class="field"><dt><code>${esc(name)}</code>${marks}</dt>${says || values || start || inside ? `<dd>${says ? `<p>${words(says)}</p>` : ""}${values}${start}${inside ? `<details class="inside"><summary>Fields of <code>${esc(name)}</code></summary>${inside}</details>` : ""}</dd>` : ""}</div>`;
}
/** The fields that must be sent come first, then the order of the example. */
function fields(s, { sends = false, above = [], skip = [], like } = {}) {
  const m = merged(s), all = Object.entries(m.properties).filter(([n]) => !skip.includes(n)), must = (n) => m.required.includes(n);
  const order = Object.keys(like ?? {}), place = (n) => (sends && must(n) ? 0 : 1e3) + (n === "id" ? -1 : order.includes(n) ? order.indexOf(n) : order.length);
  all.sort(([a], [b]) => place(a) - place(b));
  const own = all.length ? `<dl class="fields">${all.map(([n, v]) => field(n, v, { required: must(n), sends, above })).join("")}</dl>` : "";
  const several = m.variants.map((v) => {
    const it = merged(v), fixed = Object.entries(it.properties).find(([, x]) => x.enum?.length === 1), only = Object.keys(it.properties).length === 1 && !fixed ? Object.keys(it.properties)[0] : null;
    const name = fixed ? `<code>${esc(fixed[0])}</code>: <code>${esc(fixed[1].enum[0])}</code>` : only ? `<code>${esc(only)}</code>` : esc(v.$ref ? nameOf(v.$ref) : "Another form");
    const rest = fields(v, { sends, above: [...above, v], skip: fixed ? [fixed[0]] : [] });
    return `<details class="variant"><summary>${name}</summary>${it.description ? `<p>${words(it.description)}</p>` : ""}${rest || (it.description ? "" : "<p>Nothing else is sent.</p>")}</details>`;
  }).join("");
  return own + (several ? `<div class="variants"><p>${own ? "And one of these forms:" : "One of these forms:"}</p>${several}</div>` : "");
}

const bodyOf = (op) => { const [type, content] = Object.entries(op.requestBody?.content ?? {})[0] ?? []; return { type, schema: content?.schema }; };
const answerOf = (op) => { const [status, a] = Object.entries(op.responses).find(([s]) => s < 300) ?? Object.entries(op.responses)[0], [type, c] = Object.entries(a.content ?? {})[0] ?? []; return { status: Number(status), type, schema: c?.schema }; };
/** What Harbor sent in the recorded answers for each field of a shape, and for each name of a field. Another answer is shown with the same values. */
const SEEN = new Map();
function look(s, value, shape = "") {
  if (value === null || value === undefined || !s) return;
  const it = told(s), at = it.name ?? shape;
  if (Array.isArray(value)) { const items = (s.$ref ? SHAPES[nameOf(s.$ref)] : (s.oneOf?.find((x) => x.type !== "null") ?? s)).items; for (const v of value) look(items, v); return; }
  if (typeof value !== "object" || !it.inside) return;
  const m = merged(it.inside);
  for (const [k, v] of Object.entries(value)) {
    if (!m.properties[k]) continue;
    if (v !== "" && v !== null && typeof v !== "object") for (const name of [`${at}.${k}`, k]) if (!SEEN.has(name)) SEEN.set(name, v);
    look(m.properties[k], v);
  }
}
for (const { id, op } of BY_ID.values()) if (EXAMPLES[id]) look(answerOf(op).schema, EXAMPLES[id].answer);

const GENERAL = new Set(["name", "kind", "state", "title", "code", "label", "key", "value", "text", "about", "what", "type", "status", "role"]);
/** An invented value for a field: the one from reference.mjs, one that Harbor sent, or the first that the code names, such as `open`. */
function sample(shape, name, it) {
  const fits = (v) => v !== undefined && (it.type === "any" || typeof v === ({ integer: "number", number: "number", boolean: "boolean" }[it.type] ?? "string")), full = `${shape}.${name}`;
  const words = it.type === "string" ? [...(it.says ?? "").matchAll(/`([a-z][a-z_]*)`/g)].map((m) => m[1]).filter((w) => !["null", "true", "false"].includes(w)) : [], named = words[0];
  return [SAMPLES[full], SEEN.get(full), GENERAL.has(name) || /^(kind|state)$|_kind$|_state$/.test(name) || words.length > 1 ? named : undefined, SAMPLES[name], GENERAL.has(name) ? undefined : SEEN.get(name)].find(fits);
}
function madeUp(s = {}, { deep = 0, name = "", asks = true, shape = "" } = {}) {
  const it = told(s), own = it.name ?? shape, next = (n) => ({ deep: deep + 1, name: n, asks, shape: own });
  if (it.enum) return it.enum.includes(SAMPLES[`${shape}.${name}`]) ? SAMPLES[`${shape}.${name}`] : it.enum[0];
  if (/^array/.test(it.type) || it.type === "file") {
    if (Array.isArray(SAMPLES[`${shape}.${name}`])) return SAMPLES[`${shape}.${name}`];
    const items = (s.$ref ? SHAPES[nameOf(s.$ref)] : (s.oneOf?.find((x) => x.type !== "null") ?? s)).items;
    return deep > 2 || !items ? [] : [madeUp(items, { ...next(name), shape })];
  }
  if (it.inside && /^object/.test(it.type)) {
    const m = merged(it.inside), first = m.variants[0] ? merged(m.variants[0]) : { properties: {}, required: [] };
    const all = { ...m.properties, ...first.properties }, must = [...m.required, ...first.required];
    return deep > 3 ? {} : Object.fromEntries(Object.entries(all).filter(([k]) => must.includes(k)).map(([k, v]) => [k, madeUp(v, next(k))]));
  }
  if (it.type === "uuid") return asks ? `{${name.replace(/_id$/, "").replace(/ies$/, "y").replace(/([^s])s$/, "$1") || "id"}}` : "01a2a01b-365b-7524-9e54-4ee67f35a849";
  const known = /^date/.test(it.type) ? SAMPLES[`${shape}.${name}`] ?? SAMPLES[name] : sample(shape, name, it);
  if (known !== undefined) return known;
  if (/^(string|integer)/.test(it.type)) MISSING.add(`${shape}.${name}`);
  return { date: "2030-01-15", "date and time": "2030-01-15T14:00:00Z", integer: /_minor$/.test(name) ? 12900 : 1, number: 1, boolean: true, object: {}, any: {} }[it.type] ?? (/^map/.test(it.type) ? {} : name.replaceAll("_", " "));
}
/** Fields that show their own name, because reference.mjs has no value for them. `node lib/api.mjs` lists them. */
const MISSING = new Set();

/** A request in each language, under a tab. */
const tabs = (all) => `<div class="tabs panel">${all.map(([name, code, lang]) => `<section data-tab="${name}"><p class="tab-name">${name}</p>${codeBlock(code, lang)}</section>`).join("")}</div>`;

const isJson = (type) => /json/.test(type ?? "");

/** A body in which something may be sent and nothing must is shown with its first field. */
function something(schema) {
  const body = madeUp(schema), [first] = Object.entries(merged(schema).properties);
  return first && !Array.isArray(body) && !Object.keys(body).length ? { [first[0]]: madeUp(first[1], { deep: 1, name: first[0], shape: told(schema).name }) } : body;
}
export function request({ path: address, method: verb, op, id }) {
  const asks = ASKS.get(id), by = asks?.person ? "person" : asks?.open ? "none" : "key";
  if (EXAMPLES[id]) return { by, ...EXAMPLES[id] };
  const own = ownWay(op);
  const path = address.replace("{id}", `{${(thingOf(address) ?? "id").replace("person's place in the", "place in").replace(/\W+/g, "_")}}`);
  const { type, schema } = bodyOf(op), back = answerOf(op);
  const query = (op.parameters ?? []).filter((p) => p.in === "query" && p.required).map((p) => `${p.name}=${madeUp(p.schema, { name: p.name })}`).join("&");
  return { by, own, method: verb, path: path + (query && `?${query}`), body: isJson(type) ? ALSO_SENT[id] ? { ...something(schema), ...ALSO_SENT[id] } : something(schema) : undefined, key: verb !== "GET", version: takesVersion(op) ? SENT : null, file: back.type && !isJson(back.type) ? { "text/csv": "file.csv", "application/zip": "file.zip", "image/jpeg": "image.jpg" }[back.type] ?? "file" : undefined };
}
/** The version that a made request says it has read. */
const SENT = 3;
const takesVersion = (op) => (op.parameters ?? []).some((p) => p.name === "If-Match");
/** A change makes the version one higher than the one that was sent, on the record and on the part of it that was changed. */
const raised = (v) => (Array.isArray(v) ? v.map(raised) : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k === "version" && typeof x === "number" ? SENT + 1 : raised(x)])) : v);
/** What was answered when it was recorded, or else values that fit the description. */
export function response(r) {
  const e = EXAMPLES[r.id], { status, type, schema } = answerOf(r.op);
  if (e) return { status: e.status, value: e.answer, recorded: true };
  const made = isJson(type) && schema ? madeUp(schema, { asks: false }) : undefined, left = (v) => ({ ...v, ...AFTER[r.id] }), value = Array.isArray(AFTER[r.id]) ? AFTER[r.id] : !AFTER[r.id] ? made : Array.isArray(made) ? made.map(left) : left(made);
  return { status, value: takesVersion(r.op) ? raised(value) : value, type };
}
const NAMES = { 200: "OK", 201: "Created", 202: "Accepted", 204: "No content", 303: "See other", 304: "Not modified", 400: "Bad request", 401: "Unauthorized", 403: "Forbidden", 404: "Not found", 409: "Conflict", 412: "Precondition failed", 422: "Unprocessable", 428: "Precondition required", 503: "Unavailable" };
const show = (v) => (typeof v === "string" ? v : JSON.stringify(v, null, 2));
const panel = (title, more, code, lang) => `<section class="panel answer" aria-label="${title}"><p class="panel-name">${title}${more ? ` <span>${more}</span>` : ""}</p>${codeBlock(code, lang)}</section>`;

/** Every refusal a route can give: the ones its code names, and the ones that follow from what it asks for. */
function refusals({ op, id, method: verb }) {
  const asks = ASKS.get(id), own = ownWay(op), codes = new Map(Object.entries(op.responses).filter(([s]) => s >= 400).map(([s, a]) => [Number(s), a.description]));
  const need = (op.parameters ?? []).some((p) => p.name === "If-Match" && p.required), keyed = needsKey(op), sends = verb !== "GET" && verb !== "DELETE" && op.requestBody;
  if (keyed) codes.set(400, codes.get(400));
  if (asks && !asks.open && !codes.has(401)) codes.set(401);
  if ((asks?.names.length || asks?.person) && !codes.has(403)) codes.set(403);
  if (need) codes.set(428, codes.get(428));
  const code = (names) => names.map((n) => `<code>${n}</code>`);
  const why = {
    400: "The header <code>Idempotency-Key</code> is missing.", 401: asks?.open ? "The sign in did not work or has run out." : own ? `The header <code>${own.header}</code> is missing, or what it holds no longer works.` : "There is no key, or it no longer works.",
    403: asks?.person ? "A key was used, or the person may not do this." : asks?.names.length ? `The key does not have ${code(asks.names).join(asks.all ? " and " : " or ")}, or not at this club.` : "It is not allowed.",
    404: "Nothing has this id, or the key may not see it.", 409: "It cannot be done as things are now. <code>detail</code> says why.", 412: "The record was changed since you read it. Read it again.",
    422: sends ? "A field is missing or wrong. <code>field</code> says which one." : "A value is missing or wrong. <code>field</code> says which one.", 428: "The header <code>If-Match</code> is missing.", 503: "The database cannot be read right now. Ask again in a moment.",
  };
  return [...codes].sort(([a], [b]) => a - b).map(([s, own]) => ({ status: s, why: own ? `${words(own)}.` : why[s] ?? NAMES[s] ?? "" }));
}

const asksFor = ({ id, op }) => {
  const a = ASKS.get(id), own = ownWay(op);
  if (own) return `Needs the header <code>${own.header}</code>. ${words(own.about)}`;
  if (!a) return "";
  const link = (n) => `<a href="/docs/api/authentication/#permissions"><code>${n}</code></a>`;
  const what = a.names.length ? `Needs the permission ${a.names.map(link).join(a.all ? " and " : " or ")}.` : a.open ? "Works without a key." : a.signedIn ? "Any key or person can use it." : "";
  return `${what}${a.person ? " Only for a person who is signed in, and never for a key." : ""}`.trim();
};

const section = (id, title, inside) => (inside ? `<section class="part"><h2 id="${id}">${title}</h2>${inside}</section>` : "");
const KEY = (must) => ({ name: "Idempotency-Key", in: "header", required: must, description: "Any text of up to 200 characters, new for each thing you want done. A repeat with the same one is not done twice. See [Repeating a request safely](/docs/api/repeating-a-request/).", schema: { type: "string" } });

/** What the code says about the whole body, or else that some of it can be left out. */
function sent(s) {
  const m = merged(s), some = Object.keys(m.properties).some((n) => !m.required.includes(n));
  return m.description ? `<p>${words(m.description)}</p>` : some && !m.variants.length ? "<p>Fields that are not marked as required can be left out.</p>" : "";
}

/** The page of one route: what it does and takes on the left, the request and its answer beside it. */
export function routePage(r) {
  const { op, path, method: verb, id, title, says, resource } = r, asked = samples(request(r)), back = response(r), good = answerOf(op);
  const all = [...(op.parameters ?? []), ...(verb === "GET" ? [] : [KEY(needsKey(op))])];
  const group = (where) => { const some = all.filter((p) => p.in === where).sort((a, b) => !!b.required - !!a.required); return some.length ? `<dl class="fields">${some.map((p) => field(p.name, { ...p.schema, description: p.description ?? p.schema?.description }, { required: p.required, sends: true, place: where, thing: thingOf(path), above: [] })).join("")}</dl>` : ""; };
  const { type, schema } = bodyOf(op), array = schema && told(schema);
  const body = !schema ? "" : !isJson(type) ? `<p>The file itself, as <code>${esc(type)}</code>.</p>` : `${/^array/.test(array.type) ? `<p>An ${esc(array.type)}, each with:</p>` : ""}${sent(array.inside ?? schema)}${fields(array.inside ?? schema, { sends: true, above: array.name ? [array.name] : [], like: [request(r).body].flat()[0] })}`;
  const what = good.schema && isJson(good.type) ? told(good.schema) : null;
  const codes = Object.entries(op.responses).filter(([s]) => s < 400);
  const lines = codes.map(([s, a]) => { const [t, c] = Object.entries(a.content ?? {})[0] ?? []; return `<p class="status"><code>${s}</code> ${NAMES[s] ?? ""}<span>${c?.schema && isJson(t) ? esc(told(c.schema).type) : t ? `the file, as ${esc(t === "*/*" ? "an image" : t)}` : Number(s) === 304 ? "nothing has changed" : "no body"}</span></p>`; }).join("");
  const inside = what?.inside ? `${/^array/.test(what.type) ? "<p>Each object has:</p>" : ""}${fields(what.inside, { above: what.name ? [what.name] : [], like: [back.value].flat()[0] })}` : "";
  const wrong = refusals(r);
  const html = `<div class="route"><header class="route-head"><h1>${esc(title)}</h1><p class="says">${words(says)}</p>
<div class="address" data-copy="path">${method(verb)}<code>${esc(path).replace(/\//g, "/<wbr>")}</code></div><p class="asks">${asksFor({ id, op })}</p></header>
<div class="sample">${tabs(asked)}${panel("Response", back.value === undefined ? `${back.status} ${NAMES[back.status] ?? ""}` : back.recorded ? `${back.status}` : `${back.status}, example values`, back.value === undefined ? (back.type || typeof back.value === "string" ? "The file itself." : "No body.") : show(back.value), "json")}</div>
<div class="route-body">${section("path", "Path parameters", group("path"))}${section("query", "Query parameters", group("query"))}${section("headers", "Headers", group("header"))}${section("body", "Body", body)}${section("response", "Response", lines + inside)}${section("errors", "Errors", wrong.length ? `<dl class="errors">${wrong.map((e) => `<div><dt><a href="/docs/api/errors/#${e.status}"><code>${e.status}</code></a></dt><dd>${e.why}</dd></div>`).join("")}</dl>` : "")}</div></div>`;
  return { html, headings: [] };
}

/** An example of the shape itself: from a recorded answer that is one or has one in it, or made to fit. */
function example(name) {
  for (const want of [(s) => s?.$ref && nameOf(s.$ref) === name, (s) => s?.type === "array" && s.items.$ref && nameOf(s.items.$ref) === name]) for (const r of ROUTES) {
    const e = EXAMPLES[r.id], schema = answerOf(r.op).schema;
    if (e?.answer && want(schema)) { const v = Array.isArray(e.answer) ? e.answer[0] : e.answer; if (v) return v; }
  }
  return null;
}
const fits = (name) => madeUp({ $ref: `#/components/schemas/${name}` }, { asks: false });

/** The page of a resource: what it is made of, and its routes. */
export function resourcePage(r) {
  const list = `<nav class="panel endpoints" aria-label="Routes"><p class="panel-name">Routes</p><ul>${r.routes.map((x) => `<li><a href="${x.address}"><span>${esc(x.title)}</span>${method(x.method)}<code>${esc(x.path)}</code></a></li>`).join("")}</ul></nav>`;
  const s = r.object && SHAPES[r.object], real = s && example(r.object), of = s?.description && !/`If-Match`/.test(s.description) ? `<p>${words(s.description)}</p>` : "";
  return { headings: [], html: `<div class="route resource"><header class="route-head"><h1>${esc(r.name)}</h1><p class="says">${words(r.about)}</p></header>
<div class="sample">${list}${s ? panel("Example", real ? "" : "example values", show(real ?? fits(r.object)), "json") : ""}</div>
<div class="route-body">${s ? section("fields", "Fields", of + fields({ $ref: `#/components/schemas/${r.object}` }, { above: [r.object], like: real ?? {} })) : ""}</div></div>` };
}

/** Both as Markdown, with the request in curl. */
const site = (href) => `https://harborforclubs.com${href.slice(0, -1)}.md`;
export function plainRoute(r) {
  const e = response(r), flat = (list) => list.map(([n, s, must]) => { const t = told(s), says = said(n, s); return `- \`${n}\` (${t.type}${must ? ", required" : ""})${says ? `: ${says.replace(/\n/g, " ").replace(/\]\(\/([^)#]*?)\/(#[^)]*)?\)/g, "](https://harborforclubs.com/$1.md$2)")}` : ""}`; }).join("\n");
  const params = (r.op.parameters ?? []).map((p) => [p.name, { ...p.schema, description: p.description ?? PLACES[`${p.in}.${p.name}`]?.replace("{thing}", thingOf(r.path) ?? "record") }, p.required]), { type, schema } = bodyOf(r.op), m = isJson(type) ? merged(schema) : null;
  const body = m && Object.entries(m.properties).map(([n, s]) => [n, s, m.required.includes(n)]);
  return [`# ${r.title}`, `\`${r.method} ${r.path}\``, r.says, noTags(asksFor(r), "").replace(/&[a-z]+;/g, ""), params.length ? `## Parameters\n\n${flat(params)}` : "", body?.length ? `## Body\n\n${flat(body)}` : "", `## Request\n\n\`\`\`sh\n${samples(request(r))[0][1]}\n\`\`\``, e.value === undefined ? `## Response\n\n${e.status}` : `## Response\n\n${e.status}${e.recorded ? "" : ", with example values"}\n\n\`\`\`json\n${show(e.value)}\n\`\`\``].filter(Boolean).join("\n\n");
}
export const plainResource = (r) => `# ${r.name}\n\n${r.about}\n\n${r.routes.map((x) => `- [${x.title}](${site(x.address)}): \`${x.method} ${x.path}\``).join("\n")}${r.object ? `\n\n## Example\n\n\`\`\`json\n${show(example(r.object) ?? fits(r.object))}\n\`\`\`` : ""}`;

/** The list of resources on the first page of the reference. Each has the id its page had there before. */
export const resourceList = () => PARTS.map((p) => `<h3 id="part-${slug(p.name)}">${esc(p.name)}</h3><ul class="list">${p.resources.map((r) => `<li id="${r.slug}"><a href="${r.path}">${esc(r.name)}</a><span>${words(r.about)}</span></li>`).join("")}</ul>`).join("");
export const plainList = () => PARTS.map((p) => `### ${p.name}\n\n${p.resources.map((r) => `- [${r.name}](${site(r.path)}): ${r.about}`).join("\n")}`).join("\n\n");

/** Where each route and each shape is told now, for links to the reference as it was: `#addPerson`, `#shape-person`. */
export function moved() {
  const to = Object.fromEntries(ROUTES.map((r) => [r.id, r.address]));
  for (const r of [...RESOURCES].reverse()) if (r.object) to[`shape-${slug(r.object)}`] = r.path;
  const look = (x, address, seen = new Set()) => { if (!x || typeof x !== "object") return; if (typeof x.$ref === "string") { const n = nameOf(x.$ref); if (seen.has(n)) return; seen.add(n); to[`shape-${slug(n)}`] ??= address; look(SHAPES[n], address, seen); } for (const v of Object.values(x)) look(v, address, seen); };
  for (const r of ROUTES) look(r.op, r.address);
  return to;
}

/** Fields without a word about them, for whoever writes the comments in the code. */
export function unexplained() {
  const out = [];
  for (const [name, s] of Object.entries(SHAPES)) for (const part of [s, ...(s.allOf ?? []), ...(s.oneOf ?? [])]) for (const [n, v] of Object.entries(part.properties ?? {})) if (!told(v).says && !told(v).enum && FIELDS[n] !== "") out.push({ shape: name, field: n, site: FIELDS[n] });
  for (const r of ROUTES) for (const p of r.op.parameters ?? []) if (!p.description && !p.schema?.description) out.push({ shape: `${r.method} ${r.path}`, field: `${p.name} (${p.in})`, site: said(p.name, p.schema, p.in, thingOf(r.path)) });
  return out;
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const all = unexplained(), none = all.filter((f) => !f.site), by = Map.groupBy(none, (f) => f.shape);
  console.log(`${all.length} fields have no explanation in the code. ${all.length - none.length} of them have a general one from reference.mjs. These ${none.length} have none:\n`);
  for (const [shape, list] of [...by].sort(([a], [b]) => a.localeCompare(b))) console.log(`${shape}: ${list.map((f) => f.field).join(", ")}`);
  for (const r of RESOURCES) { resourcePage(r); r.routes.forEach(routePage); }
  console.log(`\n${MISSING.size} fields have no example value in reference.mjs: ${[...MISSING].join(", ") || "none"}`);
}
