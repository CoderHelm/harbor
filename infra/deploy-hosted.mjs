/**
 * Puts a release on the Harbor that is hosted for others. GitHub runs it (.github/workflows/hosted.yml).
 *
 *   node infra/deploy-hosted.mjs --host app.example.com --dist dist --role <arn> --boundary <arn> --yes
 *
 * AWS takes a release back when requests fail in the first ten minutes. After that this asks the
 * address itself. When it does not answer with the new version, the template that was there before
 * goes in again, and the run ends as failed.
 *
 * With --email and --zone it makes the stack when it is not there yet.
 */
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { aws, awsInTerminal } from "../installer/lib/aws.mjs";
import { change, missing, output, settle, signedIn, stackOf, why, withTemplate } from "../installer/lib/commands.mjs";
import { readRelease } from "./deploy-demo.mjs";
import { mayDeploy } from "./lib/needs.mjs";
import { answers, sayer, version } from "./lib/quiet.mjs";

const REGION = "us-east-1";
const HOST = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
const newer = (a, b) => {
  const [x, y] = [a, b].map((v) => v.slice(1).split(".").map(Number));
  return (x[0] - y[0] || x[1] - y[1] || x[2] - y[2]) > 0;
};

export async function deploy(o, io) {
  if (!HOST.test(o.host ?? "")) throw new Error("--host needs the address, such as app.example.com.");
  for (const name of ["role", "boundary", "dist"]) if (!o[name]) throw new Error(`--${name} is needed. See infra/deploys/README.md.`);
  const name = `harbor-${o.name}`;
  const release = io.readRelease(o.dist);
  const at = { ...await signedIn(io).then((who) => ({ account: who.Account })), name, region: REGION };
  const there = await stackOf(io, name, REGION).catch((e) => { if (missing(e)) return undefined; throw e; });
  if (!there) return create(o, io, at, release);

  if (there.Parameters.find((p) => p.ParameterKey === "Demo")?.ParameterValue === "on") throw new Error(`${name} is a demo. Its own deploy is infra/deploy-demo.mjs.`);
  if (!/^(CREATE|UPDATE|UPDATE_ROLLBACK)_COMPLETE$/.test(there.StackStatus)) throw new Error(`${name} is ${there.StackStatus}. Wait until it has settled, or look at it in the AWS console.`);
  const now = output(there, "Version");
  if (now === release.version) {
    if (await answers(io, o.host, now)) { io.say(`${name} runs ${now} already.`); return 0; }
    throw new Error(`${name} has ${now}, but its address does not answer with it.`);
  }
  if (!newer(release.version, now)) throw new Error(`${release.version} is older than ${now}, which is running. Nothing was changed.`);

  await mayDeploy(io, { ...o, template: release.template, there, region: REGION });

  // Kept from before, so that going back needs nothing from outside.
  const { TemplateBody: body } = await io.aws(["cloudformation", "get-template", "--stack-name", name, "--template-stage", "Original"], { region: REGION });
  const before = { version: now, template: typeof body === "string" ? body : JSON.stringify(body) };
  const how = { role: o.role, given: { RolesBoundary: o.boundary } };

  const after = await change(io, at, there, release, { ...how, sure: async () => o.yes || /^y(es)?$/i.test(await io.ask("Deploy (yes/no)")) });
  if (!after) { io.say("Nothing was changed."); return 1; }
  if (after.StackStatus !== "UPDATE_COMPLETE") throw new Error(`AWS took ${release.version} back. ${now} is running.\n${await why(io, name, REGION)}`);
  if (await answers(io, o.host, release.version)) { io.say(`${name} runs ${release.version}.`); return 0; }

  io.say(`The address does not answer with ${release.version}. Going back to ${now}.`);
  const back = await change(io, at, after, before, { ...how, sure: async () => true });
  if (back.StackStatus !== "UPDATE_COMPLETE") throw new Error(`${release.version} does not answer, and going back to ${now} did not work. Look at ${name} now.\n${await why(io, name, REGION)}`);
  const well = await answers(io, o.host, now);
  throw new Error(well ? `${release.version} did not answer, so ${now} is back and answers.` : `${release.version} did not answer. ${now} is back in place, but does not answer either. Look at ${name} now.`);
}

async function create(o, io, at, release) {
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(o.email ?? "") || !o.zone) throw new Error(`${at.name} is not there yet. To make it, give --email, for the first admin and alarms, and --zone.`);
  // One Harbor for one club is an install like any other. This is for many, and a release has to know how.
  const known = JSON.parse(release.template).Parameters;
  if (!known.Hosting) throw new Error(`${release.version} cannot hold more than one team yet. Nothing was made.`);
  // The stack asks this too, but only once its first parts are made. A role that may not ask leaves it to the stack.
  const { AccountLimit: limit } = await io.aws(["lambda", "get-account-settings"], { region: REGION }).catch(() => ({}));
  if (limit && limit.UnreservedConcurrentExecutions < 160) throw new Error(`This account has ${limit.UnreservedConcurrentExecutions} of Lambda's concurrent executions free, and many teams need 160. Ask AWS for more under Service Quotas, Lambda, Concurrent executions. Nothing was made.`);
  await mayDeploy(io, { ...o, template: release.template, region: REGION });
  io.say(`${at.name} is not there yet. Making it with ${release.version}.`);
  if (!o.yes && !/^y(es)?$/i.test(await io.ask("Make it (yes/no)"))) { io.say("Nothing was made."); return 1; }
  const wanted = { AdminEmail: o.email, Stage: o.name, Hosting: "many", Hostname: o.host, HostedZone: o.zone, DatabaseMin: "0.5", RolesBoundary: o.boundary, AccountInNames: "off" };
  const parameters = Object.entries(wanted).filter(([k]) => known[k]).map(([ParameterKey, ParameterValue]) => ({ ParameterKey, ParameterValue }));
  return withTemplate(io, { ...at, template: release.template }, async (url) => {
    await io.aws(["cloudformation", "create-stack", "--stack-name", at.name, "--template-url", url, "--capabilities", "CAPABILITY_NAMED_IAM", "--role-arn", o.role, "--parameters", JSON.stringify(parameters)], { region: REGION });
    const stack = await settle(io, at.name, REGION);
    if (stack.StackStatus !== "CREATE_COMPLETE") throw new Error(`The stack was not made, and AWS took it back.\n${await why(io, at.name, REGION)}`);
    if (!await answers(io, o.host, release.version)) throw new Error("The stack is there, but its address does not answer yet. A new address can take a while.");
    io.say(`${at.name} runs ${release.version}. Now fill in its gateway and secret, and set Making back to none: infra/deploys/README.md`);
    return 0;
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const text = { type: "string" };
  const { values } = parseArgs({ options: { host: text, email: text, zone: text, dist: text, role: text, boundary: text, name: { ...text, default: "hosted" }, yes: { type: "boolean", default: false } } });
  const said = sayer([values.host, values.email, values.zone, values.role, values.boundary]);
  const lines = createInterface({ input: process.stdin, output: process.stdout });
  const io = { aws, awsInTerminal, readRelease, version, say: said(console.log), ask: (q) => lines.question(`${q}: `), wait: (s) => new Promise((r) => setTimeout(r, s * 1000)) };
  deploy(values, io).then((code) => { process.exitCode = code; }, (e) => { said(console.error)(e.message); process.exitCode = 1; }).finally(() => lines.close());
}
