/**
 * Reads what releases/<version>.md says about a release, and refuses when it keeps silent about the database.
 *
 *   node infra/releases/notes.mjs --version v0.2.0 --last last --out notes.json
 *
 * `last` is the folder infra/releases/last.sh filled. The file may begin with these lines:
 *   Restarts the database: 10 seconds     Whoever updates is told so before pressing the button.
 *   Slow steps: 40 minutes                Harbor adds up those of skipped releases, and leaves an update that takes too long to a person.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { signerOf } from "../../installer/lib/signature.mjs";
import { build } from "../build.mjs";

const LINES = {
  seconds: [/^restarts\b/i, /^Restarts the database: ([1-9]\d{0,3}) seconds$/, "Restarts the database: 10 seconds"],
  minutes: [/^slow steps\b/i, /^Slow steps: ([1-9]\d{0,3}) minutes$/, "Slow steps: 40 minutes"],
};
const LONGEST = 3500;
const parts = (v) => v.slice(1).split(".").map(Number);
export const newer = (a, b) => { const [x, y] = [parts(a), parts(b)]; return (x[0] - y[0] || x[1] - y[1] || x[2] - y[2]) > 0; };

/** Everything in a template that makes a running database server start again when it changes. */
export function restarts(template) {
  const found = {};
  for (const [id, { Type, Properties: p }] of Object.entries(template.Resources)) {
    if (/^AWS::RDS::DB(Cluster)?ParameterGroup$/.test(Type)) found[id] = p.Parameters;
    if (Type === "AWS::RDS::DBCluster") found[id] = [p.EngineVersion, p.DBClusterParameterGroupName, p.Port];
    if (Type === "AWS::RDS::DBInstance") found[id] = [p.EngineVersion, p.DBInstanceClass, p.DBParameterGroupName];
  }
  return JSON.stringify(found);
}

export function read(text) {
  const lines = text.trim().split("\n"), said = {};
  for (;;) {
    const [name, [, whole, example]] = Object.entries(LINES).find(([, [starts]]) => starts.test(lines[0] ?? "")) ?? ["", []];
    if (!name) return { ...said, notes: lines.join("\n").trim() };
    const number = lines.shift().match(whole)?.[1];
    if (!number || said[name]) throw new Error(`A line at the top has to read like "${example}" and be there once, or not at all.`);
    said[name] = Number(number);
  }
}

/** What latest.json says besides the version: the notes, and every release that restarted the database or has slow steps, so that they count for one who skipped it as well. */
export function notes({ version, text, template, last }) {
  const { seconds, minutes, notes } = read(text);
  if (!notes) throw new Error(`releases/${version}.md says nothing.`);
  if (notes.length > LONGEST) throw new Error(`releases/${version}.md is longer than ${LONGEST} characters. Link to a page for the rest.`);
  if (last) {
    if (!newer(version, last.latest.version)) throw new Error(`${version} is not newer than ${last.latest.version}, which is out.`);
    const same = restarts(template) === restarts(last.template);
    if (!same && !seconds) throw new Error(`The database's settings are not those of ${last.latest.version}, so it restarts. Say so in the first line of releases/${version}.md: "Restarts the database: 10 seconds".`);
    if (same && seconds) throw new Error(`The database's settings are those of ${last.latest.version}, so it does not restart. Take the first line out of releases/${version}.md.`);
  }
  // Nobody updates to the first release.
  const added = (name, value) => ({ ...last?.latest[name], ...(last && value ? { [version]: value } : {}) });
  // For each key, the last release that was signed with it. An install that is older than a key goes through that release.
  if (last && !last.signer) throw new Error(`The installer doesn't know the key that ${last.latest.version} was signed with. Leave a key in the list until a release signed with the next one is out.`);
  const through = last ? { ...last.latest.through, [last.signer]: last.latest.version } : {};
  return { notes, restarts: added("restarts", seconds), minutes: added("minutes", minutes), through };
}

/** The installer refuses a release older than itself, so it has to know which one it came with. */
export function sameInstaller(version, installer) {
  if (`v${installer}` !== version) throw new Error(`package.json says ${installer}. Set its version to ${version.slice(1)}, so that the installer knows which release it came with.`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values: { version, last, out } } = parseArgs({ options: { version: { type: "string" }, last: { type: "string" }, out: { type: "string" } } });
  const { version: installer } = JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8"));
  sameInstaller(version, installer);
  const template = build({ version, program: "0".repeat(64) });
  const file = new URL(`../../releases/${version}.md`, import.meta.url);
  if (!existsSync(file)) throw new Error(`releases/${version}.md is missing. It says what is new for whoever runs Harbor.`);
  const of = (name) => readFileSync(join(last, name)), json = (name) => JSON.parse(of(name));
  const before = existsSync(join(last, "latest.json")) ? { latest: json("latest.json"), template: json("harbor.json") } : undefined;
  if (before) before.signer = signerOf(of("SHA256SUMS"), of("SHA256SUMS.sigstore.json"), before.latest.version);
  writeFileSync(out, JSON.stringify(notes({ version, text: readFileSync(file, "utf8"), template, last: before })));
  console.log(before ? `Compared with ${before.latest.version}.` : "The first release.");
}
