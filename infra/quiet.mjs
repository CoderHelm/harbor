/** Runs a command and leaves numbers and names of the account out of what it prints, on GitHub:  node infra/quiet.mjs bash site/infra/deploy.sh --yes */
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { sayer } from "./lib/quiet.mjs";

const said = sayer([]);
const [command, ...args] = process.argv.slice(2);
const it = spawn(command, args, { stdio: ["inherit", "pipe", "pipe"] });
const out = [[it.stdout, console.log], [it.stderr, console.error]].map(([from, to]) => new Promise((done) => createInterface({ input: from }).on("line", said(to)).on("close", done)));
it.on("error", (e) => { said(console.error)(e.message); process.exitCode = 1; });
it.on("close", (code) => Promise.all(out).then(() => { process.exitCode = code ?? 1; }));
