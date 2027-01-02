/**
 * The same request in curl, JavaScript and Python. `{person}` in an address or a body is an id one has read before.
 * `by` says who calls: a program with its `key`, a `person` with the cookie of their sign in, or anyone at all (`none`).
 * `own` is what a route asks for in place of a key, such as the link to sign or the token of a member: its header and the variable it stands in.
 */
const KEY = { header: "X-Api-Key", env: "HARBOR_KEY", before: "" };
const upper = (name) => name.replace(/([A-Z])/g, "_$1").toUpperCase();
const fill = (text, to) => text.replace(/\{(\w+)\}/g, (_, name) => to(upper(name)));
const indent = (lines, by) => lines.map((line) => `${by}${line},\n`).join("");

function curl({ verb, path, json, headers, by, file, opens }) {
  const out = [`curl ${verb === "GET" ? "" : `-X ${verb} `}"$HARBOR${fill(path, (n) => `$${n}`)}"`];
  if (by === "person") out.push("-b cookies.txt");
  for (const [name, value] of headers) out.push(value.includes('"') ? `-H '${name}: ${value}'` : `-H "${name}: ${{ KEY: `${opens.before}$${opens.env}`, NEW: "$(uuidgen)" }[value] ?? value}"`);
  // With an id in it the body has to be read by the shell, and single quotes would stop that.
  if (json) out.push(/\{\w+\}/.test(json) ? `-d @- <<EOF\n${fill(json, (n) => `$${n}`)}\nEOF` : `-d '${json.replace(/'/g, "'\\''")}'`);
  if (file) out.push(`-o ${file}`);
  return out.join(" \\\n  ");
}

function js({ verb, path, json, headers, by, file, opens }) {
  const start = { key: `const { HARBOR, ${opens.env} } = process.env;`, none: "const { HARBOR } = process.env;", person: "// On a page of your Harbor, for a person who is signed in." }[by];
  const to = fill(path, (n) => `\${${n}}`), url = by === "person" ? (to === path ? `"${path}"` : `\`${to}\``) : `\`\${HARBOR}${to}\``;
  const lines = headers.map(([name, value]) => `"${name}": ${{ KEY: opens.before ? `\`${opens.before}\${${opens.env}}\`` : opens.env, NEW: "crypto.randomUUID()" }[value] ?? (value.includes('"') ? `'${value}'` : `"${value}"`)}`);
  const options = [];
  if (verb !== "GET") options.push(`method: "${verb}"`);
  if (lines.length) options.push(lines.length === 1 ? `headers: { ${lines[0]} }` : `headers: {\n${indent(lines, "    ")}  }`);
  if (json) options.push(`body: JSON.stringify(${fill(json, (n) => `\${${n}}`).replace(/"\$\{(\w+)\}"/g, "$1").replace(/^(\s*)"(\w+)":/gm, "$1$2:").replace(/\n/g, "\n  ")})`);
  const long = url.length > 46, call = `const response = await fetch(${long ? "url" : url}${options.length ? `, {\n${indent(options, "  ")}}` : ""});`;
  return `${start}\n\n${long ? `const url = ${url};\n` : ""}${call}\n${file ? "const file = await response.arrayBuffer();" : "const data = await response.json();"}`;
}

/** A value as Python writes it. */
function literal(value, pad) {
  if (value === null) return "None";
  if (typeof value === "boolean") return value ? "True" : "False";
  if (Array.isArray(value)) return `[${value.map((x) => literal(x, pad)).join(", ")}]`;
  if (typeof value === "object") return `{\n${Object.entries(value).map(([k, x]) => `${pad}    "${k}": ${literal(x, `${pad}    `)},\n`).join("")}${pad}}`;
  if (typeof value === "string") return /^\{\w+\}$/.test(value) ? upper(value.slice(1, -1)) : JSON.stringify(value);
  return String(value);
}

function python({ verb, path, body, headers, file, opens }) {
  const to = fill(path, (n) => `{${n}}`), fresh = headers.some(([, value]) => value === "NEW");
  const lines = headers.filter(([name]) => name !== "Content-Type").map(([name, value]) => `"${name}": ${{ KEY: `${opens.before ? `"${opens.before}" + ` : ""}os.environ["${opens.env}"]`, NEW: "str(uuid.uuid4())" }[value] ?? (value.includes('"') ? `'${value}'` : `"${value}"`)}`);
  const inside = [`os.environ["HARBOR"]\n    + ${to === path ? "" : "f"}"${to}"`];
  if (lines.length) inside.push(`headers={\n${indent(lines, "        ")}    }`);
  if (body !== undefined) inside.push(`json=${literal(body, "    ")}`);
  return `import os, ${fresh ? "uuid, " : ""}requests\n\nresponse = requests.${verb.toLowerCase()}(\n${indent(inside, "    ")})\n${file ? "data = response.content" : "data = response.json()"}`;
}

/** `[name, code, language]` for each language. A person signs in with a browser, so there is no Python for what only people can do. */
export function samples({ method: verb, path, body, version, key, file, by = "key", own }) {
  const opens = own ?? KEY, headers = [], json = body === undefined ? null : JSON.stringify(body, null, 2);
  if (by === "key") headers.push([opens.header, "KEY"]);
  // Another site cannot send this one, so a change made with a cookie has to carry it.
  if (by === "person" && verb !== "GET") headers.push(["X-Harbor-Request", "1"]);
  if (version) headers.push(["If-Match", `"${version}"`]);
  if (key) headers.push(["Idempotency-Key", "NEW"]);
  if (json) headers.push(["Content-Type", "application/json"]);
  const all = { verb, path, body, json, headers, by, file, opens };
  return [["curl", curl(all), "sh"], ["JavaScript", js(all), "js"], ...(by === "person" ? [] : [["Python", python(all), "python"]])];
}
