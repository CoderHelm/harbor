import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const HELP = `Harbor in your own AWS account.

  npx -y github:CoderHelm/harbor              Install Harbor, one question at a time
  npx -y github:CoderHelm/harbor status       Where it is, what it runs and whether it is well
  npx -y github:CoderHelm/harbor update       Update to the newest release
  npx -y github:CoderHelm/harbor uninstall    Delete it. A last copy of the database is always kept

On a server with many teams, for whoever runs it. None of it shows what is in a team:

  teams                          Which teams there are, their version, size and last use
  teams close <team> --by <you>  Let nobody in any more. Nothing is thrown away
  teams open <team> --by <you>   Open it again
  teams help <team> --by <you>   A link in, while an administrator of the team lets support in
  teams invite <email> --by <you>
                                 Let somebody make a team while sign up is closed
  teams copies <team>            The copies there are of a team, and what was put back
  teams restore <team> --by <you> --from <copy>
                                 Put one team back as it was. The others are not touched

Options: --name prod  --region us-east-1  --version v1.2.3  --email you@example.com  --yes
         --restore <snapshot>  Install with the database kept from an earlier install
         --role <arn>          Update with a role of your own, when an update says it needs one`;

const STAGE = /^[a-z][a-z0-9]{0,14}$/;
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const REGION = /^[a-z]{2}(-gov)?-[a-z]+-\d$/;
/** A new install leaves the account's number out of its names. A release from before there was a choice does not know the question. */
export const namesOf = (template) => (template.includes('"AccountInNames"') ? { AccountInNames: "off" } : {});
export const missing = (error) => /does not exist/.test(error.message);

/** One part of a stack, by its name in the template. Asked for by name, because AWS lists only the first 100 parts of a stack. */
export async function partOf(io, stack, id, region) {
  const { StackResources: [part] } = await io.aws(["cloudformation", "describe-stack-resources", "--stack-name", stack, "--logical-resource-id", id], { region })
    .catch((e) => { if (missing(e)) return { StackResources: [] }; throw e; });
  return part;
}

export function options(args) {
  const out = { command: "install", yes: false };
  const names = new Set(["name", "region", "version", "email", "restore", "by", "from", "role"]);
  const words = [];
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === "--yes") out.yes = true;
    else if (a === "--help" || a === "-h") out.command = "help";
    else if (a.startsWith("--")) {
      const [name, inline] = a.slice(2).split(/=(.*)/s);
      if (!names.has(name)) throw new Error(`There is no option --${name}.\n\n${HELP}`);
      out[name] = inline ?? args[++i];
      if (!out[name]) throw new Error(`--${name} needs a value.`);
    } else if (i === 0) out.command = a;
    else if (out.command === "teams" && words.length < 2) words.push(a);
    else throw new Error(`"${a}" was not expected.\n\n${HELP}`);
  }
  if (out.command === "teams") [out.what = "list", out.team] = words;
  if (out.name && !STAGE.test(out.name)) throw new Error("--name takes up to 15 lower case letters and digits, starting with a letter.");
  if (out.region && !REGION.test(out.region)) throw new Error(`"${out.region}" is not an AWS region.`);
  return out;
}

async function until(io, question, usual, fine, wrong) {
  for (;;) {
    const answer = await io.ask(question, usual);
    if (fine(answer)) return answer;
    io.say(`  ${wrong}`);
  }
}
const yes = async (io, o, question, usual = "yes") => o.yes || /^y(es)?$/i.test(await io.ask(`${question} (yes/no)`, usual));

export async function signedIn(io) {
  try {
    return await io.aws(["sts", "get-caller-identity"]);
  } catch (error) {
    if (/not installed/.test(error.message)) throw error;
    io.say("  You are not signed in to AWS. Opening a sign-in with `aws sso login`.");
    if (!io.awsInTerminal(["sso", "login"])) throw new Error("Sign in to AWS first, with `aws configure sso` or by setting AWS_PROFILE, then run this again.");
    return io.aws(["sts", "get-caller-identity"]);
  }
}

export const stackOf = async (io, name, region) => (await io.aws(["cloudformation", "describe-stacks", "--stack-name", name], { region })).Stacks[0];
export const output = (stack, key) => stack.Outputs?.find((o) => o.OutputKey === key)?.OutputValue;

/** Waits for a stack to settle, saying what it is working on. */
export async function settle(io, name, region) {
  let said = "";
  for (;;) {
    const stack = await stackOf(io, name, region);
    if (!stack.StackStatus.endsWith("_IN_PROGRESS")) return stack;
    if (stack.StackStatus !== said) io.say(`  ${(said = stack.StackStatus).toLowerCase().replaceAll("_", " ")}`);
    await io.wait(15);
  }
}

/** The first things that failed are the cause. What follows is the clean-up. */
export async function why(io, name, region) {
  const { StackEvents: events } = await io.aws(["cloudformation", "describe-stack-events", "--stack-name", name, "--max-items", "200"], { region });
  const failed = events.filter((e) => e.ResourceStatus.endsWith("_FAILED") && !/cancelled/i.test(e.ResourceStatusReason ?? "")).reverse().slice(0, 3);
  const said = failed.map((e) => `  ${e.LogicalResourceId}: ${e.ResourceStatusReason}`);
  // What AWS finds before it starts is listed only here. An older AWS CLI does not know the command.
  if (failed.some((e) => /DescribeEvents/.test(e.ResourceStatusReason ?? ""))) {
    const found = await io.aws(["cloudformation", "describe-events", "--stack-name", name, "--filter", "FailedEvents=true"], { region }).catch(() => ({}));
    const reasons = (found.OperationEvents ?? []).filter((e) => e.ValidationStatusReason).map((e) => `  ${e.LogicalResourceId}: ${e.ValidationStatusReason}`);
    if (reasons.length) return [...new Set(reasons)].slice(0, 5).join("\n");
  }
  return said.join("\n");
}

/**
 * CloudFormation takes a template this size only from a bucket. Harbor makes a private one
 * for the minutes it is needed and deletes it again.
 */
export async function withTemplate(io, { account, region, template }, use) {
  const bucket = `harbor-install-${account}-${region}-${Date.now().toString(36)}`;
  const folder = mkdtempSync(join(tmpdir(), "harbor-"));
  const file = join(folder, "harbor.json");
  writeFileSync(file, template);
  await io.aws(["s3api", "create-bucket", "--bucket", bucket, ...(region === "us-east-1" ? [] : ["--create-bucket-configuration", `LocationConstraint=${region}`])], { region });
  try {
    await io.aws(["s3api", "put-object", "--bucket", bucket, "--key", "harbor.json", "--body", file, "--expected-bucket-owner", account], { region });
    return await use(`https://${bucket}.s3.${region}.amazonaws.com/harbor.json`);
  } finally {
    rmSync(folder, { recursive: true, force: true });
    await io.aws(["s3api", "delete-object", "--bucket", bucket, "--key", "harbor.json"], { region })
      .then(() => io.aws(["s3api", "delete-bucket", "--bucket", bucket], { region }))
      .catch(() => io.say(`  The bucket ${bucket} could not be deleted. It holds only Harbor's public template. Delete it when you like.`));
  }
}

async function where(io, o) {
  const who = await signedIn(io);
  const usual = o.region ?? io.env.AWS_REGION ?? io.env.AWS_DEFAULT_REGION ?? "us-east-1";
  const region = o.region ?? (o.yes ? usual : await until(io, "AWS region", usual, (a) => REGION.test(a), "That is not a region, such as us-east-1."));
  const stage = o.name ?? (o.yes ? "prod" : await until(io, "A short name for this install", "prod", (a) => STAGE.test(a), "Up to 15 lower case letters and digits, starting with a letter."));
  return { account: who.Account, arn: who.Arn, region, name: `harbor-${stage}`, stage };
}

async function install(io, o) {
  io.say("Harbor setup. Nothing is made until you say yes at the end.\n\nStep 1 of 3: where");
  const at = await where(io, o);
  io.say(`  Signed in to account ${at.account} as ${at.arn}`);
  const there = await stackOf(io, at.name, at.region).catch((e) => { if (missing(e)) return undefined; throw e; });
  if (/^ROLLBACK_(COMPLETE|FAILED)$/.test(there?.StackStatus)) throw new Error(`An earlier try left an empty stack ${at.name}. Delete it with \`uninstall\`, then install again.`);
  if (there) throw new Error(`${at.name} is already installed in ${at.region}. Use \`status\` or \`update\`, or choose another name.`);

  io.say("\nStep 2 of 3: you and your club");
  const good = (a) => EMAIL.test(a);
  if (o.email && !good(o.email)) throw new Error(`"${o.email}" is not an email address.`);
  if (o.yes && !o.email) throw new Error("--yes needs --email too.");
  const email = o.email ?? await until(io, "Your email. You become the first admin and get alarms there", "", good, "That is not an email address.");
  const parameters = { AdminEmail: email, Stage: at.stage, ...(o.restore && { RestoreFromSnapshot: o.restore }) };
  if (!o.yes) {
    parameters.AutoUpdate = await yes(io, o, "Update by itself, Sundays at 03:00 in your time zone", "no") ? "on" : "off";
    if (parameters.AutoUpdate === "on") parameters.UpdateTimezone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  }

  const release = await io.fetchRelease(o.version ?? "latest");
  io.say(`\nStep 3 of 3: check\n  Harbor     ${release.version}\n  Account    ${at.account}\n  Region     ${at.region}\n  Stack      ${at.name}\n  First admin ${email}${o.restore ? `\n  Starts from ${o.restore}` : ""}`);
  io.say("  AWS charges your account for what Harbor uses. Prices: https://aws.amazon.com/rds/aurora/pricing/");
  Object.assign(parameters, namesOf(release.template));
  if (!await yes(io, o, "Install")) { io.say("Nothing was made."); return 1; }
  return withTemplate(io, { ...at, template: release.template }, async (url) => {
    await io.aws(["cloudformation", "create-stack", "--stack-name", at.name, "--template-url", url, "--capabilities", "CAPABILITY_NAMED_IAM", "--parameters", JSON.stringify(Object.entries(parameters).map(([ParameterKey, ParameterValue]) => ({ ParameterKey, ParameterValue })))], { region: at.region });
    io.say("Installing. This usually takes 15 to 25 minutes. You can close this window: AWS carries on.");
    const stack = await settle(io, at.name, at.region);
    if (stack.StackStatus !== "CREATE_COMPLETE") throw new Error(`The install did not finish, and AWS took it back.\n${await why(io, at.name, at.region)}`);
    io.say(`\nHarbor is ready: ${output(stack, "Address")}\nYour first password is in an email to ${email}. Next, open Move data to bring your members in.`);
    return 0;
  });
}

/** Whom the alarms reach. AWS sends nothing to an address until the link in its first email is pressed. */
async function hearing(io, at) {
  try {
    const topic = await partOf(io, at.name, "Alerts", at.region);
    const { Subscriptions: all } = await io.aws(["sns", "list-subscriptions-by-topic", "--topic-arn", topic.PhysicalResourceId], { region: at.region });
    const waiting = all.filter((s) => s.SubscriptionArn === "PendingConfirmation");
    const said = all.filter((s) => !waiting.includes(s)).map((s) => `  Emails   ${s.Endpoint} gets the alarms`);
    if (!said.length) said.push("  Emails   NOBODY gets the alarms");
    return [...said, ...waiting.map((s) => `  Emails   ${s.Endpoint} has to press the link in the email from AWS first`)];
  } catch {
    return ["  Emails   AWS does not say whom the alarms reach"];
  }
}

async function status(io, o) {
  const at = await where(io, o);
  const stack = await stackOf(io, at.name, at.region).catch((e) => { throw missing(e) ? new Error(`${at.name} is not installed in ${at.region}.`) : e; });
  const address = output(stack, "Address");
  const { MetricAlarms: alarms } = await io.aws(["cloudwatch", "describe-alarms", "--alarm-name-prefix", `${at.name}-`], { region: at.region });
  const ringing = alarms.filter((a) => a.StateValue === "ALARM");
  io.say(`  Address  ${address ?? "not ready"}\n  Version  ${output(stack, "Version") ?? "not ready"}\n  Stack    ${stack.StackStatus}`);
  for (const a of ringing) io.say(`  ALARM    ${a.AlarmName}: ${a.AlarmDescription ?? a.StateReason}`);
  if (!ringing.length) io.say(`  Alarms   none of ${alarms.length} ringing`);
  for (const line of await hearing(io, at)) io.say(line);
  return ringing.length || !/_COMPLETE$/.test(stack.StackStatus) || /ROLLBACK/.test(stack.StackStatus) ? 1 : 0;
}

/** Things that hold data. An update that would replace or remove one is never applied. */
const HOLDS_DATA = new Set(["AWS::RDS::DBCluster", "AWS::S3::Bucket", "AWS::Cognito::UserPool"]);
/** A change after which the servers of the database start again. */
const restarts = (c) => /^AWS::RDS::DB(Cluster)?ParameterGroup$/.test(c.ResourceType)
  || (/^AWS::RDS::DB(Cluster|Instance)$/.test(c.ResourceType) && (c.Details ?? []).some((d) => ["EngineVersion", "DBInstanceClass"].includes(d.Target?.Name)));

/** What Harbor's own update role may not change. CloudFormation goes on using that role after the first update from Harbor. */
const RIGHTS = new Set(["Boundary", "DeployRole"]);

async function update(io, o) {
  const at = await where(io, o);
  const stack = await stackOf(io, at.name, at.region).catch((e) => { throw missing(e) ? new Error(`${at.name} is not installed in ${at.region}.`) : e; });
  const release = await io.fetchRelease(o.version ?? "latest");
  const now = output(stack, "Version");
  if (release.version === now) { io.say(`Harbor ${now} is the newest.`); return 0; }
  const parts = (v) => (v ?? "v0.0.0").slice(1).split(".").map(Number);
  const [a, b] = [parts(release.version), parts(now)];
  if ((a[0] - b[0] || a[1] - b[1] || a[2] - b[2]) < 0) throw new Error(`${release.version} is older than ${now}. Harbor only moves forward.`);
  const after = await change(io, at, stack, release, { role: o.role, sure: () => yes(io, o, "Update") });
  if (!after) { io.say("Nothing was changed."); return 1; }
  if (after.StackStatus !== "UPDATE_COMPLETE") throw new Error(`The update was taken back. Harbor ${now} is still running.\n${await why(io, at.name, at.region)}`);
  io.say(`Harbor is now ${release.version}.`);
  return 0;
}

/**
 * Puts another release in a stack that is there, and waits until it has settled. AWS takes it back
 * by itself when requests start to fail within ten minutes. Answers with the stack, or with nothing
 * when the person says no. `given` are settings to change, and `role` is what CloudFormation works with.
 */
export async function change(io, at, stack, release, { sure, role, given = {} }) {
  return withTemplate(io, { ...at, template: release.template }, async (url) => {
    const { Parameters: known } = await io.aws(["cloudformation", "get-template-summary", "--template-url", url], { region: at.region });
    const has = (name) => known.some((k) => k.ParameterKey === name);
    const kept = stack.Parameters.filter((p) => has(p.ParameterKey) && !(p.ParameterKey in given)).map((p) => ({ ParameterKey: p.ParameterKey, UsePreviousValue: true }));
    const set = Object.entries(given).filter(([name]) => has(name)).map(([ParameterKey, ParameterValue]) => ({ ParameterKey, ParameterValue }));
    const name = `to-${release.version.replaceAll(".", "-")}-${Date.now().toString(36)}`;
    const alarm = output(stack, "FailingAlarm");
    const on = ["--stack-name", at.name, "--change-set-name", name];
    await io.aws(["cloudformation", "create-change-set", ...on, "--template-url", url, "--capabilities", "CAPABILITY_NAMED_IAM", "--parameters", JSON.stringify([...kept, ...set]), ...(role ? ["--role-arn", role] : []),
      ...(alarm ? ["--rollback-configuration", JSON.stringify({ MonitoringTimeInMinutes: 10, RollbackTriggers: [{ Arn: alarm, Type: "AWS::CloudWatch::Alarm" }] })] : [])], { region: at.region });
    let made;
    do { await io.wait(5); made = await io.aws(["cloudformation", "describe-change-set", ...on], { region: at.region }); } while (/PENDING|IN_PROGRESS/.test(made.Status));
    const drop = () => io.aws(["cloudformation", "delete-change-set", ...on], { region: at.region });
    if (made.Status !== "CREATE_COMPLETE") { await drop(); throw new Error(`AWS did not accept the update: ${made.StatusReason}`); }
    const changes = made.Changes.map((c) => c.ResourceChange);
    const lost = changes.filter((c) => HOLDS_DATA.has(c.ResourceType) && (c.Action === "Remove" || (c.Action === "Modify" && c.Replacement === "True")));
    if (lost.length) { await drop(); throw new Error(`This update would replace ${lost.map((c) => c.LogicalResourceId).join(", ")}, which holds your data, so it was not applied.`); }
    if (!role && stack.RoleARN?.includes(":role/harbor-update/") && changes.some((c) => RIGHTS.has(c.LogicalResourceId))) {
      await drop();
      throw new Error(`This release needs more permission than the update role of ${at.name} can give, and AWS uses that role for this stack. Nothing was changed. An administrator runs this once: npx -y github:CoderHelm/harbor update --name ${at.name.slice("harbor-".length)} --region ${at.region} --version ${release.version} --role <the ARN of a role that CloudFormation may take and that may change IAM>`);
    }
    io.say(`Harbor ${output(stack, "Version")} to ${release.version}: ${changes.length} changes. ${changes.some(restarts) ? "The database restarts, so for a moment Harbor does not answer. Otherwise it keeps running" : "It keeps running"}, and is taken back if requests start to fail within ten minutes.`);
    if (!await sure()) { await drop(); return undefined; }
    await io.aws(["cloudformation", "execute-change-set", ...on], { region: at.region });
    await io.wait(5);
    return settle(io, at.name, at.region);
  });
}

async function uninstall(io, o) {
  const at = await where(io, o);
  const stack = await stackOf(io, at.name, at.region).catch((e) => { throw missing(e) ? new Error(`${at.name} is not installed in ${at.region}.`) : e; });
  io.say(`This deletes ${at.name} in ${at.region}, account ${at.account}. Nobody can use it any more.\nA last snapshot of the database is kept, and so are the files unless you set KeepFilesOnDelete to false.`);
  // Deleting is typed out by a person, also with --yes.
  if (await io.ask(`Type ${at.name} to delete it`) !== at.name) { io.say("Nothing was deleted."); return 1; }
  const [role, boundary, database] = await Promise.all(["DeployRole", "Boundary", "Database"].map(async (id) => (await partOf(io, stack.StackId, id, at.region))?.PhysicalResourceId));
  await io.aws(["cloudformation", "delete-stack", "--stack-name", stack.StackId], { region: at.region });
  io.say("Deleting. This usually takes 15 to 25 minutes.");
  // A deleted stack is found only by its full id.
  const after = await settle(io, stack.StackId, at.region);
  if (after.StackStatus !== "DELETE_COMPLETE") throw new Error(`Some of it could not be deleted. Run this again, or look at the stack in the AWS console.\n${await why(io, stack.StackId, at.region)}`);
  // The stack was deleted through this role, so it could not go with it.
  try {
    if (role) {
      await io.aws(["iam", "delete-role-policy", "--role-name", role, "--policy-name", "deploy"]);
      await io.aws(["iam", "delete-role", "--role-name", role]);
    }
    if (boundary) await io.aws(["iam", "delete-policy", "--policy-arn", boundary]);
  } catch (error) {
    io.say(`  The update role ${role} and its limit ${boundary} are left over and harmless. Delete them in the IAM console. AWS said: ${error.message}`);
  }
  // The firewall of an install in another region is made by a function, and AWS may not let go of it in time.
  if (at.region !== "us-east-1") {
    const walls = await io.aws(["wafv2", "list-web-acls", "--scope", "CLOUDFRONT"], { region: "us-east-1" }).catch(() => ({}));
    if (walls.WebACLs?.some((w) => w.Name === at.name)) io.say(`  The firewall ${at.name} is left over, and AWS charges for it. Delete it in the AWS WAF console, under Global (CloudFront).`);
  }
  const kept = await io.aws(["rds", "describe-db-cluster-snapshots", "--db-cluster-identifier", database ?? at.name, "--snapshot-type", "manual"], { region: at.region }).catch(() => ({}));
  const last = (kept.DBClusterSnapshots ?? []).toSorted((a, b) => String(a.SnapshotCreateTime).localeCompare(String(b.SnapshotCreateTime))).at(-1)?.DBClusterSnapshotIdentifier;
  io.say(last ? `Deleted. Your database is kept as ${last}.\nTo start again from it: npx -y github:CoderHelm/harbor install --name ${at.stage} --region ${at.region} --restore ${last}`
    : "Deleted. The last snapshot of the database is listed in the RDS console, under Snapshots.");
  return 0;
}

const size = (bytes) => (bytes === null ? "" : `${Math.round(bytes / 1024 / 1024)} MB`);
const minute = (time) => time.slice(0, 16).replace("T", " ");
const day = (time) => (time ?? "never").slice(0, 10);

/** Asks the one function that looks after teams. Whoever may invoke it in this account may do this. */
async function teams(io, o) {
  if (!["list", "close", "open", "help", "invite", "copies", "restore"].includes(o.what)) throw new Error(`There is no "teams ${o.what}".\n\n${HELP}`);
  if (o.what === "copies" ? !o.team : o.what !== "list" && !(o.team && o.by)) throw new Error(`Say which team, and who you are: teams ${o.what} tidewater --by "Your name"`);
  if (o.what === "restore" && !o.from) throw new Error(`Say where from: --from with the id of a copy, "before" to take back the last restore, or the address of a server AWS brought back.`);
  const at = await where(io, o);
  if (o.what === "restore" && !await yes(io, o, `Put ${o.team} back from ${o.from}? What was changed there since is no longer shown`, "no")) { io.say("Nothing was changed."); return 1; }
  const folder = mkdtempSync(join(tmpdir(), "harbor-"));
  const file = join(folder, "answer.json");
  let told;
  try {
    const ask = o.what === "list" ? { do: "list" } : { do: o.what, [o.what === "invite" ? "email" : "team"]: o.team, ...(o.what !== "copies" && { by: o.by }), ...(o.what === "restore" && { from: o.from }) };
    const ran = await io.aws(["lambda", "invoke", "--function-name", `${at.name}-operator`, "--cli-binary-format", "raw-in-base64-out", "--payload", JSON.stringify(ask), file], { region: at.region })
      .catch((e) => { throw /ResourceNotFound/.test(e.message) ? new Error(`${at.name} in ${at.region} does not hold many teams.`) : e; });
    if (ran.FunctionError) throw new Error(`That did not work. The log /aws/lambda/${at.name}-operator says why.`);
    told = JSON.parse(readFileSync(file, "utf8"));
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
  if (told.problem) throw new Error(told.problem);
  if (told.invited) io.say(`${told.invited} can make a team now. They sign in with that email at ${told.url}. Harbor has not written to them.`);
  else if (told.url) io.say(`Open this within 5 minutes. It works once. The team sees that you came.\n${told.url}\nThey let support in until ${told.until}.`);
  else if (told.team) io.say(`${told.team} is ${told.state}.`);
  else if (told.restore) io.say(`Harbor begins within a minute. ${o.team} works on until the copy is in place and proven. See how it goes with: teams copies ${o.team}`);
  else if (told.copies) {
    for (const c of told.copies) io.say(`${c.id}  ${minute(c.made_at)}  ${size(c.bytes)}  ${c.proved_at ? `put back to try it on ${day(c.proved_at)}, in ${c.proved_seconds} seconds` : "not tried"}`);
    if (!told.copies.length) io.say("There is no copy yet.");
    for (const r of told.restores) io.say(`${minute(r.asked_at)}  ${r.practice ? "tried" : "put back"} from ${r.source} by ${r.by}: ${r.state}${r.problem ? `, ${r.problem}` : ""}`);
  } else {
    const rows = told.teams.map((t) => [t.address, t.name, t.state, t.version === null ? "" : t.version < told.newest ? `${t.version}, behind` : String(t.version), size(t.bytes), day(t.last_used_at)]);
    const all = [["Address", "Name", "State", "Version", "Size", "Last used"], ...rows];
    const wide = all[0].map((_, n) => Math.max(...all.map((r) => r[n].length)));
    for (const r of all) io.say(r.map((c, n) => c.padEnd(wide[n])).join("  ").trimEnd());
    for (const t of told.teams.filter((t) => t.problem)) io.say(`\n${t.address}: ${t.problem}`);
  }
  return 0;
}

const commands = { install, status, update, uninstall, teams };

export async function main(args, io) {
  const o = options(args);
  if (o.command === "help") { io.say(HELP); return 0; }
  const command = Object.hasOwn(commands, o.command) ? commands[o.command] : undefined;
  if (!command) throw new Error(`There is no command "${o.command}".\n\n${HELP}`);
  return command(io, o);
}
