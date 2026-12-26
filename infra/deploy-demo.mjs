/**
 * Puts a version of Harbor on the public demo, with your own AWS sign-in.
 *
 *   infra/package.sh v0.1.1 dist
 *   node infra/deploy-demo.mjs --host demo.example.com --email you@example.com --dist dist
 *
 * Without --dist it takes a published release: the newest, or the one given with --version.
 * The host name's zone has to be in the same account. It is looked up, so nothing about the
 * account is written down here. The stack makes a certificate for the host name, or uses the
 * one given with --certificate and its ARN.
 *
 * From GitHub it goes without a person: --zone says what would be looked up, --role is what
 * CloudFormation works with, and --boundary limits every role in the stack (see infra/deploys).
 * There, nothing about the account is printed.
 */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { aws, awsInTerminal } from "../installer/lib/aws.mjs";
import { missing, namesOf, output, settle, signedIn, stackOf, why, withTemplate } from "../installer/lib/commands.mjs";
import { fetchRelease } from "../installer/lib/release.mjs";
import { mayDeploy } from "./lib/needs.mjs";
import { answers, sayer, version } from "./lib/quiet.mjs";

// CloudFront reads its certificate, and the firewall in front of it, only from here.
const REGION = "us-east-1";
const HOST = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;

/** The release in a folder made by package.sh, each file checked against the sums beside it. */
export function readRelease(folder, read = readFileSync) {
  const sums = read(join(folder, "SHA256SUMS")).toString();
  const checked = (name) => {
    const bytes = read(join(folder, name));
    if (!sums.includes(`${createHash("sha256").update(bytes).digest("hex")}  ${name}`)) throw new Error(`${name} is not the file SHA256SUMS names. Run infra/package.sh again.`);
    return bytes;
  };
  checked("harbor.zip");
  return { version: JSON.parse(checked("latest.json")).version, template: checked("harbor.json"), program: resolve(folder, "harbor.zip") };
}

/** The public zone in this account that a host name belongs to. The closest one wins. */
export function zoneFor(host, zones) {
  const inside = zones.filter((z) => !z.Config?.PrivateZone && (`${host}.` === z.Name || `${host}.`.endsWith(`.${z.Name}`)));
  const zone = inside.sort((a, b) => b.Name.length - a.Name.length)[0];
  if (!zone) throw new Error(`No public Route 53 zone in this account holds ${host}.`);
  return zone.Id.split("/").pop();
}

export async function deploy(o, io) {
  if (!HOST.test(o.host ?? "")) throw new Error("--host needs the demo's own address, such as demo.example.com.");
  const name = `harbor-${o.name}`;
  const { Account: account } = await signedIn(io);
  const there = await stackOf(io, name, REGION).catch((e) => { if (missing(e)) return undefined; throw e; });
  if (!there && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(o.email ?? "")) throw new Error("--email needs an address for alarms.");
  // The template asks for this too, and the program refuses a real club. This says it before anything is touched.
  if (there && there.Parameters.find((p) => p.ParameterKey === "Demo")?.ParameterValue !== "on") throw new Error(`${name} is an install and not a demo. Choose another --name.`);
  if (there && !/^(CREATE|UPDATE|UPDATE_ROLLBACK)_COMPLETE$/.test(there.StackStatus)) throw new Error(`${name} is ${there.StackStatus}. ${there.StackStatus === "ROLLBACK_COMPLETE" ? "Delete that empty stack first." : "Wait until it has settled."}`);
  const zone = o.zone ?? zoneFor(o.host, (await io.aws(["route53", "list-hosted-zones"])).HostedZones);
  const release = o.dist ? io.readRelease(o.dist) : await io.fetchRelease(o.version ?? "latest");
  const now = there && output(there, "Version");
  // Any other version will do, also a lower one: a build of main is v0.0 and a number, and a release goes over it.
  if (now === release.version) { io.say(`The demo already runs ${now}. A changed program needs another version.`); return 0; }

  io.say(`Account  ${account}\nStack    ${name}, ${REGION}\nAddress  https://${o.host}\nVersion  ${now ? `${now} to ` : ""}${release.version}`);
  // With your own sign-in and no role, you may do what you may do.
  if (o.role && o.boundary) await mayDeploy(io, { role: o.role, boundary: o.boundary, template: release.template, host: o.host, zone, there, region: REGION });
  if (there) io.say("Every copy of the demo that is open now ends.");
  if (!o.yes && !/^y(es)?$/i.test(await io.ask("Deploy (yes/no)"))) { io.say("Nothing was changed."); return 1; }

  const parameters = { ...(o.email && { AdminEmail: o.email }), Stage: o.name, Hostname: o.host, HostedZone: zone, ...(o.certificate && { DomainCertificateArn: o.certificate }), Demo: "on", DatabaseMin: "0", DatabaseMax: "2", KeepFilesOnDelete: "false", ...(o.boundary && { RolesBoundary: o.boundary }), ...(!there && namesOf(release.template)) };
  const kept = (there?.Parameters ?? []).map((p) => p.ParameterKey).filter((k) => !(k in parameters)).map((ParameterKey) => ({ ParameterKey, UsePreviousValue: true }));
  const given = Object.entries(parameters).map(([ParameterKey, ParameterValue]) => ({ ParameterKey, ParameterValue }));
  // A program that is not published yet goes into the stack's own bucket, where the stack looks
  // first. It is taken only when it is exactly the file the template names.
  const put = async () => {
    if (!release.program) return true;
    const { StackResources: parts } = await io.aws(["cloudformation", "describe-stack-resources", "--stack-name", name], { region: REGION });
    const bucket = parts.find((p) => p.LogicalResourceId === "ReleaseBucket" && /_COMPLETE$/.test(p.ResourceStatus))?.PhysicalResourceId;
    if (!bucket) return false;
    await io.aws(["s3api", "put-object", "--bucket", bucket, "--key", `${release.version}/harbor.zip`, "--body", release.program, "--expected-bucket-owner", account], { region: REGION });
    return true;
  };
  return withTemplate(io, { account, region: REGION, template: release.template }, async (url) => {
    if (there) await put();
    await io.aws(["cloudformation", there ? "update-stack" : "create-stack", "--stack-name", name, "--template-url", url, "--capabilities", "CAPABILITY_NAMED_IAM", ...(o.role ? ["--role-arn", o.role] : []), "--parameters", JSON.stringify([...given, ...kept])], { region: REGION });
    io.say(there ? "Updating. This usually takes 5 to 10 minutes." : "Installing. This usually takes 20 to 30 minutes.");
    // A new stack makes the bucket in its first minute and asks for the program only after the database is up.
    for (let tries = 0; !there && !(await put()); tries++) {
      if (tries > 40) throw new Error(`${name} did not make its bucket. Look at the stack in the AWS console.`);
      await io.wait(5);
    }
    const stack = await settle(io, name, REGION);
    if (!["CREATE_COMPLETE", "UPDATE_COMPLETE"].includes(stack.StackStatus)) throw new Error(`The deploy did not finish, and AWS took it back.\n${await why(io, name, REGION)}`);
    if (await answers(io, o.host, release.version)) { io.say(`The demo runs ${release.version} at https://${o.host}`); return 0; }
    throw new Error(`The stack is in place, but https://${o.host} does not answer with ${release.version} yet. A new address can take a while. Open it in some minutes.`);
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const text = { type: "string" };
  const { values } = parseArgs({ options: { host: text, email: text, dist: text, version: text, certificate: text, zone: text, role: text, boundary: text, name: { ...text, default: "demo" }, yes: { type: "boolean", default: false } } });
  const said = sayer([values.host, values.email, values.zone, values.role, values.boundary, values.certificate]);
  const lines = createInterface({ input: process.stdin, output: process.stdout });
  const io = {
    aws, awsInTerminal, fetchRelease, readRelease, say: said(console.log), ask: (q) => lines.question(`${q}: `), wait: (s) => new Promise((r) => setTimeout(r, s * 1000)),
    version,
  };
  deploy(values, io).then((code) => { process.exitCode = code; }, (e) => { said(console.error)(e.message); process.exitCode = 1; }).finally(() => lines.close());
}
