/**
 * The status page of a Harbor: makes it, and writes about incidents. infra/status/README.md.
 *
 *   node infra/status/status.mjs make --watch harbor.example.com [--host status.example.com --zone <id>] [--install harbor-prod]
 *   node infra/status/status.mjs open "Payments are slow" --parts payments --text "We are looking at it."
 *   node infra/status/status.mjs update <id> --text "..."
 *   node infra/status/status.mjs close <id> --text "..."
 *   node infra/status/status.mjs list
 */
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { aws, awsInTerminal } from "../../installer/lib/aws.mjs";
import { missing, output, settle, signedIn, stackOf, why } from "../../installer/lib/commands.mjs";
import { template } from "./template.mjs";

// Certificates for CloudFront are kept there, so everything is.
const REGION = "us-east-1";
const PARTS = ["sign-in", "api", "database", "booking", "payments", "email"];
const PAGE = { "index.html": "text/html; charset=utf-8", "status.css": "text/css; charset=utf-8", "status.js": "text/javascript; charset=utf-8" };
const here = (file) => fileURLToPath(new URL(file, import.meta.url));
const conflict = (e) => /PreconditionFailed|ConditionalRequestConflict/.test(e.message);

const put = (io, bucket, key, body, type, age, more = []) => io.aws(["s3api", "put-object", "--bucket", bucket, "--key", key, "--body", body, "--content-type", type, "--cache-control", `max-age=${age}`, ...more], { region: REGION });

/** Hands `use` a folder that is gone afterwards. */
async function inFolder(use) {
  const folder = mkdtempSync(join(tmpdir(), "harbor-status-"));
  try { return await use(folder); } finally { rmSync(folder, { recursive: true, force: true }); }
}

async function make(io, o, name) {
  if (!o.watch) throw new Error("--watch needs the address of the Harbor to look at, such as harbor.example.com.");
  if (!!o.host !== !!o.zone) throw new Error("--host and --zone go together: the page's address, and the Route 53 zone it is in.");
  if (o["club-host"] && !o.club) throw new Error("--club-host needs --club.");
  await signedIn(io);
  const there = await stackOf(io, name, REGION).catch((e) => { if (missing(e)) return undefined; throw e; });
  const given = { Watch: o.watch, Hostname: o.host, HostedZone: o.zone, Install: o.install, InstallRegion: o["install-region"], Mails: o.mails ? "yes" : undefined, Club: o.club, ClubHost: o["club-host"], GitHubSubject: o.github };
  // What is not said again stays as it was.
  const kept = new Set((there?.Parameters ?? []).map((p) => p.ParameterKey));
  const parameters = Object.entries(given).filter(([k, v]) => v !== undefined || kept.has(k)).map(([ParameterKey, v]) => (v === undefined ? { ParameterKey, UsePreviousValue: true } : { ParameterKey, ParameterValue: v }));
  io.say(`${name} in ${REGION}: a bucket, CloudFront, and a function that looks at https://${o.watch} once a minute. About $1 a month: infra/status/README.md.`);
  if (!o.yes && !/^y(es)?$/i.test(await io.ask(`${there ? "Change" : "Make"} it (yes/no) `))) { io.say("Nothing was changed."); return 1; }
  await inFolder(async (folder) => {
    const file = join(folder, "status.json");
    writeFileSync(file, JSON.stringify(template()));
    await io.aws(["cloudformation", there ? "update-stack" : "create-stack", "--stack-name", name, "--template-body", `file://${file}`, "--capabilities", "CAPABILITY_IAM", "--parameters", JSON.stringify(parameters)], { region: REGION })
      .catch((e) => { if (!/No updates are to be performed/.test(e.message)) throw e; });
  });
  const stack = await settle(io, name, REGION);
  if (!/^(CREATE|UPDATE)_COMPLETE$/.test(stack.StackStatus)) throw new Error(`AWS did not make it.\n${await why(io, name, REGION)}`);
  const bucket = output(stack, "Bucket");
  await put(io, bucket, "inter.woff2", here("../../site/fonts/inter.woff2"), "font/woff2", 86400);
  for (const [file, type] of Object.entries(PAGE)) await put(io, bucket, file, here(`page/${file}`), type, 300);
  // Never over what is there: that is the history.
  await inFolder(async (folder) => {
    const file = join(folder, "incidents.json");
    writeFileSync(file, JSON.stringify({ home: `https://${o.watch}`, incidents: [] }));
    await put(io, bucket, "incidents.json", file, "application/json", 20, ["--if-none-match", "*"]).catch((e) => { if (!conflict(e)) throw e; });
  });
  io.say(`The page is at ${output(stack, "Address")}. The first check comes within a minute or two.`);
  return 0;
}

/** Changes what is written about incidents. When somebody else wrote in between, it reads theirs and tries again. */
async function written(io, bucket, change) {
  for (let turn = 1; ; turn++) {
    const done = await inFolder(async (folder) => {
      const file = join(folder, "incidents.json");
      const { ETag } = await io.aws(["s3api", "get-object", "--bucket", bucket, "--key", "incidents.json", file], { region: REGION });
      const all = JSON.parse(readFileSync(file, "utf8"));
      const it = change(all.incidents);
      writeFileSync(file, JSON.stringify(all));
      return put(io, bucket, "incidents.json", file, "application/json", 20, ["--if-match", ETag]).then(() => it, (e) => { if (!conflict(e) || turn === 5) throw e; });
    });
    if (done) return done;
  }
}

const found = (all, id) => all.find((i) => i.id === id) ?? (() => { throw new Error(`There is no incident ${id}. \`list\` shows them.`); })();

export async function main(args, io) {
  const { values: o, positionals: [command, what] } = parseArgs({ args, allowPositionals: true, options: {
    name: { type: "string", default: "status" }, watch: { type: "string" }, host: { type: "string" }, zone: { type: "string" }, install: { type: "string" }, "install-region": { type: "string" }, mails: { type: "boolean" },
    club: { type: "string" }, "club-host": { type: "string" }, github: { type: "string" }, bucket: { type: "string" }, parts: { type: "string", default: "" }, text: { type: "string" }, yes: { type: "boolean", default: false },
  } });
  if (!/^[a-z][a-z0-9-]{0,20}$/.test(o.name)) throw new Error("--name is up to 21 lower case letters, digits and dashes.");
  const name = `harbor-${o.name}`;
  if (command === "make") return make(io, o, name);
  if (!["open", "update", "close", "list"].includes(command)) throw new Error("Say make, open, update, close or list. The file itself says how.");
  // A job on GitHub is told the bucket, since it may read nothing else.
  const bucket = o.bucket ?? output(await stackOf(io, name, REGION), "Bucket");
  const now = new Date(io.now()).toISOString().replace(/\.\d+Z$/, "Z"), text = o.text?.trim();
  if (command === "list") {
    const all = await inFolder(async (folder) => { const file = join(folder, "incidents.json"); await io.aws(["s3api", "get-object", "--bucket", bucket, "--key", "incidents.json", file], { region: REGION }); return JSON.parse(readFileSync(file, "utf8")).incidents; });
    if (!all.length) io.say("No incident was ever written about.");
    for (const i of all) io.say(`${i.id}  ${i.ended ? `${i.begun} to ${i.ended}` : `open since ${i.begun}`}  ${i.title}`);
    return 0;
  }
  if (!text) throw new Error("--text says what people should know.");
  if (command === "open") {
    const parts = o.parts.split(",").map((p) => p.trim()).filter(Boolean), wrong = parts.find((p) => !PARTS.includes(p));
    if (!what?.trim()) throw new Error('Give it a title, such as open "Payments are slow".');
    if (wrong) throw new Error(`There is no part ${wrong}. Choose from ${PARTS.join(", ")}.`);
    const it = await written(io, bucket, (all) => { const i = { id: io.id(), title: what.trim(), parts, begun: now, ended: null, updates: [{ at: now, text }] }; all.unshift(i); return i; });
    io.say(`Open as ${it.id}. The page shows it within a minute.`);
    return 0;
  }
  if (!what) throw new Error(`${command} needs the id of the incident. \`list\` shows them.`);
  await written(io, bucket, (all) => {
    const i = found(all, what);
    if (i.ended) throw new Error(`${what} was closed on ${i.ended}. Open a new one.`);
    i.updates.push({ at: now, text });
    if (command === "close") i.ended = now;
    return i;
  });
  io.say(command === "close" ? "Closed." : "Written.");
  return 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { createInterface } = await import("node:readline/promises");
  const ask = async (q) => { const r = createInterface({ input: process.stdin, output: process.stdout }); try { return await r.question(q); } finally { r.close(); } };
  const io = { aws, awsInTerminal, ask, say: console.log, wait: (s) => new Promise((r) => { setTimeout(r, s * 1000); }), now: Date.now, id: () => new Date().toISOString().slice(0, 10) + "-" + Math.random().toString(36).slice(2, 6), env: process.env };
  main(process.argv.slice(2), io).then((code) => { process.exitCode = code; }, (e) => { console.error(e.message); process.exitCode = 1; });
}
