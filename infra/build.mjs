/**
 * Writes the release: harbor.json, latest.json and SHA256SUMS.
 *
 *   node build.mjs --version v0.1.0 --program harbor.zip --out dist
 *
 * A release also has --notes, the file releases/notes.mjs wrote.
 */
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { reachable } from "./lib/reach.mjs";
import { template } from "./lib/template.mjs";

const here = dirname(fileURLToPath(import.meta.url));
export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const read = (name) => readFileSync(join(here, "functions", name), "utf8");

/** The template with every choice in it, also those that are settled already where they stand. */
export function whole({ version, program }) {
  if (!/^v\d+\.\d+\.\d+$/.test(version)) throw new Error(`${version} is not a version like v1.2.3`);
  return template({
    version, files: { "harbor.zip": program }, source: `https://github.com/CoderHelm/harbor/releases/download/${version}`,
    helper: read("helper.py"), updater: read("updater.py"), mailer: read("mailer.py"),
  });
}
export const build = (release) => reachable(whole(release));

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { version: { type: "string" }, program: { type: "string" }, out: { type: "string", default: "dist" }, notes: { type: "string" } } });
  const program = readFileSync(values.program);
  const json = JSON.stringify(build({ version: values.version, program: sha256(program) }));
  mkdirSync(values.out, { recursive: true });
  const latest = JSON.stringify({ version: values.version, sha256: sha256(json), ...(values.notes ? JSON.parse(readFileSync(values.notes, "utf8")) : { notes: "" }) });
  copyFileSync(values.program, join(values.out, "harbor.zip"));
  writeFileSync(join(values.out, "harbor.json"), json);
  writeFileSync(join(values.out, "latest.json"), latest);
  writeFileSync(join(values.out, "SHA256SUMS"), [["harbor.json", json], ["harbor.zip", program], ["latest.json", latest]].map(([n, b]) => `${sha256(b)}  ${n}\n`).join(""));
  console.log(`Wrote ${values.version} to ${values.out} (template ${Math.round(json.length / 1024)} KB)`);
}
