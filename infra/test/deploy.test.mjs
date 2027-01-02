import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { deploy, readRelease, zoneFor } from "../deploy-demo.mjs";

const zones = [
  { Id: "/hostedzone/ZOTHER", Name: "example.org.", Config: { PrivateZone: false } },
  { Id: "/hostedzone/ZINSIDE", Name: "example.com.", Config: { PrivateZone: true } },
  { Id: "/hostedzone/ZRIGHT", Name: "example.com.", Config: { PrivateZone: false } },
];

function account({ stack, answers = [], release = { version: "v0.2.0", template: "{}", program: "/dist/harbor.zip" }, bucketAfter = 2, rights = "*" } = {}) {
  const calls = [], said = [];
  let now = stack, looks = 0;
  const io = {
    say: (t) => said.push(t), ask: async () => answers.shift() ?? "", wait: async () => {}, awsInTerminal: () => false,
    readRelease: () => release, fetchRelease: async (version) => ({ version: version === "latest" ? "v0.2.0" : version, template: "{}" }), version: async () => "v0.2.0",
    aws: async (args) => {
      calls.push(args);
      switch (args[1]) {
        case "get-caller-identity": return { Account: "123456789012" };
        case "get-policy": return { Policy: { DefaultVersionId: "v1" } };
        case "get-policy-version": return { PolicyVersion: { Document: { Statement: [{ Effect: "Allow", Action: rights, Resource: "*" }] } } };
        case "list-hosted-zones": return { HostedZones: zones };
        case "describe-stacks": if (!now) throw new Error("Stack with id harbor-demo does not exist"); return { Stacks: [now] };
        case "create-stack": now = { StackStatus: "CREATE_COMPLETE", Parameters: [], Outputs: [] }; return {};
        case "update-stack": now = { ...now, StackStatus: "UPDATE_COMPLETE" }; return {};
        // As AWS does it: a stack this size is listed only up to its 100th part, and the bucket comes after that.
        case "describe-stack-resources":
          if (!args.includes("--logical-resource-id")) return { StackResources: Array.from({ length: 100 }, (_, i) => ({ LogicalResourceId: `Part${i}`, ResourceStatus: "CREATE_COMPLETE" })) };
          if (args.at(args.indexOf("--logical-resource-id") + 1) !== "ReleaseBucket") return { StackResources: [] };
          return { StackResources: ++looks >= bucketAfter ? [{ LogicalResourceId: "ReleaseBucket", PhysicalResourceId: "the-bucket", ResourceStatus: "CREATE_COMPLETE" }] : [] };
        default: return {};
      }
    },
  };
  return { io, said, did: (name) => calls.filter((c) => c[1] === name), order: () => calls.map((c) => c[1]) };
}
const demo = (version, on = "on") => ({ StackStatus: "CREATE_COMPLETE", Parameters: [{ ParameterKey: "Demo", ParameterValue: on }, { ParameterKey: "Standby", ParameterValue: "off" }], Outputs: [{ OutputKey: "Version", OutputValue: version }] });
const ROLE = "arn:aws:iam::123456789012:role/harbor-deploys/harbor-deploys-demo-service";
const o = { host: "demo.example.com", email: "ada@example.com", name: "demo", dist: "dist", yes: true };
const given = (call) => Object.fromEntries(JSON.parse(call[call.indexOf("--parameters") + 1]).map((p) => [p.ParameterKey, p.ParameterValue ?? p.UsePreviousValue]));

test("the zone is the closest public one, and a name outside them all is refused", () => {
  assert.equal(zoneFor("demo.example.com", zones), "ZRIGHT");
  assert.equal(zoneFor("example.org", zones), "ZOTHER");
  assert.throws(() => zoneFor("demo.notexample.com", zones), /No public Route 53 zone/);
});

test("a first deploy hands over the program once the bucket is there", async () => {
  const it = account();
  assert.equal(await deploy({ ...o, certificate: "arn:one" }, it.io), 0);
  const p = given(it.did("create-stack")[0]);
  assert.deepEqual([p.Demo, p.Hostname, p.HostedZone, p.DatabaseMin, p.AdminEmail, p.DomainCertificateArn], ["on", "demo.example.com", "ZRIGHT", "0", "ada@example.com", "arn:one"]);
  const put = it.did("put-object").find((c) => c.includes("the-bucket"));
  assert.ok(put.includes("v0.2.0/harbor.zip"));
  assert.equal(it.did("create-bucket").length, it.did("delete-bucket").length);
});

test("only a new demo leaves the account's number out of its names", async () => {
  const release = { version: "v0.2.0", template: '{"Parameters":{"AccountInNames":{}}}', program: "/dist/harbor.zip" };
  const made = account({ release });
  await deploy(o, made.io);
  assert.equal(given(made.did("create-stack")[0]).AccountInNames, "off");
  const there = account({ release, stack: demo("v0.1.9"), bucketAfter: 1 });
  await deploy(o, there.io);
  assert.equal(given(there.did("update-stack")[0]).AccountInNames, undefined);
  // A release from before there was a choice would refuse the answer.
  const older = account();
  await deploy(o, older.io);
  assert.equal(given(older.did("create-stack")[0]).AccountInNames, undefined);
});

test("an update without a place for the program changes nothing", async () => {
  const it = account({ stack: demo("v0.1.9"), bucketAfter: Infinity });
  await assert.rejects(deploy(o, it.io), /no bucket for the program. Nothing was changed/);
  assert.equal(it.did("update-stack").length, 0);
  assert.equal(it.did("create-bucket").length, it.did("delete-bucket").length);
});

test("an update has the program in place first, and keeps the other answers", async () => {
  const it = account({ stack: demo("v0.1.9"), bucketAfter: 1 });
  assert.equal(await deploy({ ...o, email: undefined }, it.io), 0);
  assert.ok(it.order().lastIndexOf("put-object") < it.order().indexOf("update-stack"));
  const p = given(it.did("update-stack")[0]);
  assert.equal(p.Standby, true);
  assert.equal(p.AdminEmail, undefined);
});

test("a real install is never turned into a demo", async () => {
  const it = account({ stack: demo("v0.1.0", "off") });
  await assert.rejects(deploy(o, it.io), /not a demo/);
  assert.equal(it.did("update-stack").length, 0);
});

test("a right that is missing is said while the open copies of the demo still run", async () => {
  const release = { version: "v0.2.0", template: '{"Resources":{"Dashboard":{"Type":"AWS::CloudWatch::Dashboard"}}}', program: "/dist/harbor.zip" };
  const it = account({ stack: demo("v0.1.9"), bucketAfter: 1, release, rights: "sqs:*" });
  await assert.rejects(deploy({ ...o, zone: "ZGIVEN", role: ROLE, boundary: "arn:limit" }, it.io), /cloudwatch:PutDashboard/);
  for (const change of ["update-stack", "create-bucket", "put-object"]) assert.equal(it.did(change).length, 0, change);
});

test("from GitHub it looks nothing up, and CloudFormation works with its own role", async () => {
  const it = account({ stack: demo("v0.2.1"), bucketAfter: 1 });
  assert.equal(await deploy({ ...o, email: undefined, zone: "ZGIVEN", role: ROLE, boundary: "arn:limit" }, it.io), 0);
  assert.equal(it.did("list-hosted-zones").length, 0);
  const call = it.did("update-stack")[0];
  assert.equal(call[call.indexOf("--role-arn") + 1], ROLE);
  assert.deepEqual([given(call).RolesBoundary, given(call).HostedZone], ["arn:limit", "ZGIVEN"]);
});

test("a no, the same version and a bad address change nothing", async () => {
  const no = account({ answers: ["no"] });
  assert.equal(await deploy({ ...o, yes: false }, no.io), 1);
  const same = account({ stack: demo("v0.2.0") });
  assert.equal(await deploy(o, same.io), 0);
  await assert.rejects(deploy({ ...o, host: "demo" }, account().io), /--host/);
  for (const it of [no, same]) assert.equal(it.did("create-stack").length + it.did("update-stack").length + it.did("create-bucket").length, 0);
});

test("a folder with a changed file is refused", () => {
  const sum = (b) => createHash("sha256").update(b).digest("hex");
  const files = { "harbor.zip": "zip", "harbor.json": "{}", "latest.json": '{"version":"v0.2.0"}' };
  const sums = Object.entries(files).map(([n, b]) => `${sum(b)}  ${n}\n`).join("");
  const from = (all) => (path) => Buffer.from(path.endsWith("SHA256SUMS") ? sums : all[path.split("/").pop()]);
  assert.equal(readRelease("dist", from(files)).version, "v0.2.0");
  assert.throws(() => readRelease("dist", from({ ...files, "harbor.zip": "other" })), /harbor.zip is not/);
});
