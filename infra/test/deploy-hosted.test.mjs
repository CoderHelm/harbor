import assert from "node:assert/strict";
import { test } from "node:test";
import { deploy } from "../deploy-hosted.mjs";
import { hide, sayer } from "../lib/quiet.mjs";

const ROLE = "arn:aws:iam::111122223333:role/harbor-deploys/harbor-deploys-hosted-service";
const o = { host: "app.example.com", name: "hosted", dist: "dist", role: ROLE, boundary: "arn:limit", yes: true };
const stackOn = (version, more = {}) => ({ StackStatus: "UPDATE_COMPLETE", Parameters: [{ ParameterKey: "Stage", ParameterValue: "hosted" }, { ParameterKey: "Gone", ParameterValue: "x" }], Outputs: [{ OutputKey: "Version", OutputValue: version }, { OutputKey: "FailingAlarm", OutputValue: "arn:alarm" }], ...more });

/** An account whose stack takes each version in turn. `works` are the versions that answer at the address. */
function account({ stack = stackOn("v1.0.0"), version = "v1.1.0", works = ["v1.0.0", "v1.1.0"], fails = [], template = { Parameters: { Hosting: {} } }, free, rights = "*" } = {}) {
  const calls = [], said = [];
  let now = stack, waiting;
  const io = {
    say: (t) => said.push(t), ask: async () => "no", wait: async () => {}, awsInTerminal: () => false,
    readRelease: () => ({ version, template: Buffer.from(JSON.stringify(template)) }),
    version: async () => { const v = now?.Outputs.find((x) => x.OutputKey === "Version")?.OutputValue; return works.includes(v) ? v : undefined; },
    aws: async (args) => {
      calls.push(args);
      const of = (name) => args[args.indexOf(name) + 1];
      switch (args[1]) {
        case "get-account-settings": if (free === undefined) throw new Error("not allowed"); return { AccountLimit: { UnreservedConcurrentExecutions: free } };
        case "get-caller-identity": return { Account: "111122223333" };
        case "describe-stacks": if (!now) throw new Error("Stack with id harbor-hosted does not exist"); return { Stacks: [now] };
        case "describe-stack-resources": return { StackResources: [] };
        case "get-policy": return { Policy: { DefaultVersionId: "v1" } };
        case "get-policy-version": return { PolicyVersion: { Document: { Statement: [{ Effect: "Allow", Action: rights, Resource: "*" }] } } };
        case "get-template": return { TemplateBody: { kept: "from before" } };
        case "get-template-summary": return { Parameters: [{ ParameterKey: "Stage" }, { ParameterKey: "RolesBoundary" }] };
        case "create-change-set": waiting = of("--change-set-name").match(/^to-(v\d+-\d+-\d+)-/)[1].replaceAll("-", "."); return {};
        case "describe-change-set": return { Status: "CREATE_COMPLETE", Changes: [{ ResourceChange: { LogicalResourceId: "Api", ResourceType: "AWS::Lambda::Function", Action: "Modify" } }] };
        case "execute-change-set": now = fails.includes(waiting) ? { ...now, StackStatus: "UPDATE_ROLLBACK_COMPLETE" } : stackOn(waiting); return {};
        case "create-stack": now = stackOn(version, { StackStatus: "CREATE_COMPLETE" }); return {};
        case "describe-stack-events": return { StackEvents: [{ LogicalResourceId: "Api", ResourceStatus: "UPDATE_FAILED", ResourceStatusReason: "no" }] };
        default: return {};
      }
    },
  };
  return { io, said, did: (name) => calls.filter((c) => c[1] === name), value: (call, name) => call[call.indexOf(name) + 1] };
}

test("a release goes in with the service role, watched, and the other settings stay", async () => {
  const it = account();
  assert.equal(await deploy(o, it.io), 0);
  const [set, ...more] = it.did("create-change-set");
  assert.equal(more.length, 0);
  assert.equal(it.value(set, "--role-arn"), ROLE);
  assert.deepEqual(JSON.parse(it.value(set, "--rollback-configuration")).RollbackTriggers[0].Arn, "arn:alarm");
  assert.deepEqual(JSON.parse(it.value(set, "--parameters")), [{ ParameterKey: "Stage", UsePreviousValue: true }, { ParameterKey: "RolesBoundary", ParameterValue: "arn:limit" }]);
});

test("when the address does not answer, the version before goes back in and the run fails", async () => {
  const it = account({ works: ["v1.0.0"] });
  await assert.rejects(deploy(o, it.io), /v1.0.0 is back and answers/);
  const sets = it.did("create-change-set");
  assert.deepEqual(sets.map((c) => it.value(c, "--change-set-name").split("-").slice(0, 4).join("-")), ["to-v1-1-0", "to-v1-0-0"]);
  assert.equal(it.value(sets[1], "--role-arn"), ROLE);
  // The two templates that went up: the new one, and the one that was there.
  assert.equal(it.did("put-object").length, 2);
});

test("a right that is missing is said before anything is changed", async () => {
  const template = { Parameters: { Hosting: {} }, Resources: { Dashboard: { Type: "AWS::CloudWatch::Dashboard" } } };
  for (const stack of [undefined, stackOn("v1.0.0")]) {
    const it = account({ template, rights: "sqs:*", free: 900 }), made = { ...o, email: "ada@example.com", zone: "ZGIVEN" };
    if (!stack) it.io.aws = ((aws) => async (args) => { if (args[1] === "describe-stacks") throw new Error("Stack with id harbor-hosted does not exist"); return aws(args); })(it.io.aws);
    await assert.rejects(deploy(made, it.io), /cloudwatch:PutDashboard, for AWS::CloudWatch::Dashboard/);
    for (const change of ["create-change-set", "create-stack", "create-bucket", "put-object"]) assert.equal(it.did(change).length, 0, change);
  }
});

test("a way back that does not work is said as it is", async () => {
  await assert.rejects(deploy(o, account({ works: [] }).io), /does not answer either/);
  await assert.rejects(deploy(o, account({ works: ["v1.0.0"], fails: ["v1.0.0"] }).io), /going back to v1.0.0 did not work/);
});

test("what AWS takes back itself is not put back twice", async () => {
  const it = account({ fails: ["v1.1.0"] });
  await assert.rejects(deploy(o, it.io), /AWS took v1.1.0 back/);
  assert.equal(it.did("create-change-set").length, 1);
});

test("the same release, an older one, a demo and a busy stack change nothing", async () => {
  const same = account({ version: "v1.0.0" });
  assert.equal(await deploy(o, same.io), 0);
  const older = account({ version: "v0.9.0" }), demo = account({ stack: stackOn("v1.0.0", { Parameters: [{ ParameterKey: "Demo", ParameterValue: "on" }] }) }), busy = account({ stack: stackOn("v1.0.0", { StackStatus: "UPDATE_IN_PROGRESS" }) });
  await assert.rejects(deploy(o, older.io), /older/);
  await assert.rejects(deploy(o, demo.io), /is a demo/);
  await assert.rejects(deploy(o, busy.io), /settled/);
  await assert.rejects(deploy({ ...o, role: undefined }, account().io), /--role/);
  for (const it of [same, older, demo, busy]) assert.equal(it.did("create-change-set").length + it.did("create-bucket").length, 0);
});

test("a stack that is not there is made only for many teams, and only when all is given", async () => {
  const none = (more) => { const it = account(more); it.io.aws = ((real) => async (a) => real(a))(it.io.aws); return it; };
  const it = none({ stack: null });
  await assert.rejects(deploy(o, it.io), /--email/);
  assert.equal(await deploy({ ...o, email: "ada@example.com", zone: "ZONE" }, it.io), 0);
  const call = it.did("create-stack")[0];
  assert.equal(it.value(call, "--role-arn"), ROLE);
  assert.deepEqual(JSON.parse(it.value(call, "--parameters")), [{ ParameterKey: "Hosting", ParameterValue: "many" }]);
  await assert.rejects(deploy({ ...o, email: "ada@example.com", zone: "ZONE" }, none({ stack: null, template: { Parameters: {} } }).io), /more than one team/);
});

test("on GitHub nothing of the account is said, whatever AWS answers", () => {
  const secrets = ["app.example.com", "Z0123456789ABCDEFGHIJ", "ada@example.com"];
  const error = `User: arn:aws:sts::111122223333:assumed-role/harbor-deploys-demo-github/run is not authorized on resource: arn:aws:iam::111122223333:role/x, bucket harbor-install-111122223333-us-east-1-abc, zone Z0123456789ABCDEFGHIJ, vpc-0123456789abcdef0, `
    + "distribution E2ABCDEFGHIJKL at d111111abcdef8.cloudfront.net, harbor-demo.cluster-abcdefghijkl.us-east-1.rds.amazonaws.com, mail to ada@example.com and bob@example.org, https://app.example.com";
  const out = hide(error, secrets);
  assert.doesNotMatch(out, /111122223333|arn:aws|Z0123|vpc-0|E2ABC|cloudfront\.net|amazonaws|example\.(com|org)/);
  assert.match(out, /is not authorized on resource/);
  assert.equal(hide("harbor v1.2.3 to v1.2.4: 12 changes", ["v1.2.3", undefined]), "harbor v1.2.3 to v1.2.4: 12 changes");
  const said = [];
  sayer(secrets, { GITHUB_ACTIONS: "true" })((t) => said.push(t))("Account 111122223333");
  sayer(secrets, {})((t) => said.push(t))("Account 111122223333");
  assert.deepEqual(said, ["Account (account)", "Account 111122223333"]);
});

test("nothing is made in an account without room for the requests of many teams", async () => {
  const all = { ...o, email: "ada@example.com", zone: "Z0EXAMPLE", yes: true };
  const small = account({ stack: undefined, free: 100 });
  small.io.aws = ((aws) => async (args) => { if (args[1] === "describe-stacks") throw new Error("Stack with id harbor-hosted does not exist"); return aws(args); })(small.io.aws);
  await assert.rejects(deploy(all, small.io), /many teams need 160.*Nothing was made/);
  assert.equal(small.did("create-stack").length + small.did("create-bucket").length, 0);
});
