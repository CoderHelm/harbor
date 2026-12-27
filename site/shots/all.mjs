/**
 * Takes every picture of the docs and of the front page again, for example after a screen has changed:
 *
 *   npm run pictures
 *
 * Build Harbor with `./dev` first and leave it running. This starts a demo beside it, takes the pictures from one copy of it,
 * and then those of the guides for setting up and for moving, which come from your own Harbor. HARBOR_DEMO names a demo that runs already,
 * HARBOR_BIN another program and HARBOR_URL another Harbor for the guide.
 */
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dirname, "../.."), program = process.env.HARBOR_BIN ?? join(root, "target/debug/harbor"), own = process.env.HARBOR_URL ?? "http://127.0.0.1:4600";
const answers = async (url) => (await fetch(`${url}/v1/health`).catch(() => undefined))?.ok === true;
const run = (command, args, env, cwd = join(root, "site")) => new Promise((done) => spawn(command, args, { cwd, stdio: "inherit", env: { ...process.env, ...env } }).on("exit", (code) => done(code ?? 1)).on("error", () => done(1)));

if (!(await answers(own))) throw new Error(`No Harbor answers at ${own}. Start ./dev in the root of the repository first.`);
const DATABASE_URL = process.env.DATABASE_URL ?? "postgres://harbor:harbor@127.0.0.1:54330/harbor";
const kept = mkdtempSync(join(tmpdir(), "harbor-pictures-")), demo = process.env.HARBOR_DEMO ?? "http://127.0.0.1:4617";
let server;
if (!(await answers(demo))) {
  if (process.env.HARBOR_DEMO) throw new Error(`No demo answers at ${demo}.`);
  server = spawn(program, ["serve", "--demo", "--listen", new URL(demo).host], { stdio: "ignore", env: { ...process.env, DATABASE_URL, HARBOR_FILES: join(kept, "files") } });
  let stopped = false;
  server.on("exit", () => { stopped = true; }).on("error", () => { stopped = true; });
  while (!(await answers(demo))) {
    if (stopped) throw new Error(`${program} serve --demo did not start. Run it by hand to see why.`);
    await new Promise((r) => setTimeout(r, 500));
  }
}
const env = { DATABASE_URL, HARBOR_DEMO: demo, HARBOR_STATE: join(kept, "copy.json") };
const wrong = [];
for (const [what, command, args, cwd] of [["docs", "node", ["shots/docs.mjs"]], ["front page", "node", ["shots/home.mjs"]], ["install and set up", "npm", ["run", "pictures:set-up"]], ["guide", "npm", ["run", "guide"], join(root, "web")]]) {
  if (await run(command, args, { ...env, HARBOR_BIN: program, HARBOR_URL: own }, cwd)) wrong.push(what);
}
server?.kill();
rmSync(kept, { recursive: true, force: true });
if (wrong.length) { console.error(`Not all pictures were taken: ${wrong.join(", ")}. The old ones stay where one is missing.`); process.exitCode = 1; }
