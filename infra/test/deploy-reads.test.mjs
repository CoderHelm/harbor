import assert from "node:assert/strict";
import { test } from "node:test";
import { build } from "../build.mjs";
import { may } from "../lib/may.mjs";
import { worlds } from "../lib/reach.mjs";
import { where } from "../lib/where.mjs";

const t = build({ version: "v1.2.3", program: "a".repeat(64) });

/** A value as it is in an install with the name prod, in us-east-1. What AWS makes up is `made-up`. */
const known = { "AWS::Partition": "aws", "AWS::Region": "us-east-1", "AWS::AccountId": "123456789012", Stage: "prod", Hostname: "harbor.example.com" };
const say = (v) => {
  if (Array.isArray(v)) return v.map(say);
  if (!v || typeof v !== "object") return v;
  if (v["Fn::Sub"]) return [v["Fn::Sub"]].flat()[0].replace(/\$\{([\w:.]+)\}/g, (_, name) => known[name] ?? "made-up");
  if (v.Ref) return known[v.Ref] ?? "made-up";
  if (Object.keys(v).some((k) => k.startsWith("Fn::"))) return "made-up";
  return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, say(x)]));
};
const at = (service, rest, region = "us-east-1") => `arn:aws:${service}:${region}:123456789012:${rest}`;
const ec2 = (action) => () => [action, "*"];
/** With what AWS reads a part of the stack, and its real address there, with its path. */
const READ = {
  "AWS::CloudFront::Distribution": () => ["cloudfront:GetDistribution", at("cloudfront", "distribution/made-up", "")],
  "AWS::CloudFront::Function": (p) => ["cloudfront:DescribeFunction", at("cloudfront", `function/${p.Name}`, "")],
  "AWS::CloudWatch::Alarm": () => ["cloudwatch:DescribeAlarms", "*"],
  "AWS::Cognito::UserPool": () => ["cognito-idp:DescribeUserPool", at("cognito-idp", "userpool/us-east-1_made-up")],
  "AWS::EC2::EIP": ec2("ec2:DescribeAddresses"),
  "AWS::EC2::SecurityGroup": ec2("ec2:DescribeSecurityGroups"),
  "AWS::EC2::VPCEndpoint": ec2("ec2:DescribeVpcEndpoints"),
  "AWS::Events::EventBus": (p) => ["events:DescribeEventBus", at("events", `event-bus/${p.Name}`)],
  "AWS::Events::Rule": (p) => ["events:DescribeRule", at("events", `rule/${p.EventBusName ? `${p.EventBusName}/` : ""}${p.Name}`)],
  "AWS::IAM::Role": (p) => ["iam:GetRole", at("iam", `role${p.Path ?? "/"}${p.RoleName ?? "harbor-prod-made-up"}`, "")],
  "AWS::Lambda::Function": (p) => ["lambda:GetFunction", at("lambda", `function:${p.FunctionName}`)],
  "AWS::Logs::LogGroup": () => ["logs:DescribeLogGroups", "*"],
  "AWS::RDS::DBCluster": (p) => ["rds:DescribeDBClusters", at("rds", `cluster:${p.DBClusterIdentifier}`)],
  "AWS::SES::EmailIdentity": (p) => ["ses:GetEmailIdentity", at("ses", `identity/${p.EmailIdentity}`)],
  "AWS::SQS::Queue": (p) => ["sqs:GetQueueAttributes", at("sqs", p.QueueName)],
  "AWS::WAFv2::WebACL": (p) => ["wafv2:GetWebACL", at("wafv2", `global/webacl/${p.Name}/made-up`)],
};

const byCloudFormation = { "aws:CalledVia": ["cloudformation.amazonaws.com"] };

/** What another part of the stack asks AWS about: Fn::GetAtt, or the same inside Fn::Sub. A Ref is known without asking. */
function asked(template) {
  const found = new Map();
  const look = (v, by) => {
    if (Array.isArray(v)) return v.forEach((x) => look(x, by));
    if (!v || typeof v !== "object") return;
    const inText = [v["Fn::Sub"]].flat().filter((x) => typeof x === "string").flatMap((x) => [...x.matchAll(/\$\{(\w+)\.[\w.]+\}/g)].map((m) => m[1]));
    for (const id of [...[v["Fn::GetAtt"]].flat().slice(0, 1).filter(Boolean).map((x) => x.split(".")[0]), ...inText]) found.set(id, [...(found.get(id) ?? []), by]);
    Object.values(v).forEach((x) => look(x, by));
  };
  for (const [id, r] of Object.entries(template.Resources)) look(r.Properties, id);
  look(template.Outputs, "an output");
  return found;
}

function unread(template) {
  const kinds = worlds(template).filter((yes) => yes.has("UpdatesItself")), wrong = [];
  for (const [id, by] of asked(template)) {
    const part = template.Resources[id];
    // The helper answers these itself, and CloudFormation keeps the answer.
    if (part.Type.startsWith("Custom::")) continue;
    assert.ok(READ[part.Type], `Say in READ with what AWS reads ${part.Type}.`);
    for (const kind of ["HoldsOne", "HoldsMany"]) {
      const yes = kinds.find((w) => w.has(kind) && (!part.Condition || w.has(part.Condition)));
      if (!yes) continue;
      const [action, on] = READ[part.Type](say(where(part.Properties, ...yes)));
      const own = say(where(part.Properties.Tags ?? part.Properties.UserPoolTags ?? [], ...yes));
      const tags = Object.fromEntries((Array.isArray(own) ? own.map((g) => [g.Key, g.Value]) : Object.entries(own)).map(([k, v]) => [`aws:ResourceTag/${k}`, v]));
      const policy = say(where(template.Resources.DeployRole.Properties.Policies, ...yes))[0].PolicyDocument;
      if (!may(policy, action, on, { ...tags, ...byCloudFormation })) wrong.push(`${by[0]} asks about ${id}: ${action} on ${on}`);
    }
  }
  return [...new Set(wrong)];
}

test("the update role can read everything that one part of the stack asks about another", () => {
  assert.ok(asked(t).size > 50);
  assert.deepEqual(unread(t), []);
});

test("one that lies under a path the role cannot read is found", () => {
  const other = structuredClone(t);
  other.Resources.UpdaterRole.Properties.Path = { "Fn::Sub": "/elsewhere/${Stage}/" };
  assert.deepEqual(unread(other), ["Updater asks about UpdaterRole: iam:GetRole on arn:aws:iam::123456789012:role/elsewhere/prod/harbor-prod-updater"]);
});

test("the update role works only through CloudFormation, and on this stack", () => {
  known["AWS::StackId"] = "arn:aws:cloudformation:us-east-1:123456789012:stack/harbor-prod/1";
  const policy = say(where(t.Resources.DeployRole.Properties.Policies, "UpdatesItself", "HoldsOne"))[0].PolicyDocument;
  const cluster = at("rds", "cluster:harbor-prod");
  for (const via of [["cloudformation.amazonaws.com"], ["cloudformation.amazonaws.com", "lambda.amazonaws.com"]]) assert.ok(may(policy, "rds:ModifyDBCluster", cluster, { "aws:CalledVia": via }), via.join());
  // Called by itself there is no such key, and another service is not CloudFormation.
  for (const has of [{}, { "aws:CalledVia": ["athena.amazonaws.com"] }]) assert.equal(may(policy, "rds:ModifyDBCluster", cluster, has), false, JSON.stringify(has));
  for (const action of ["cloudformation:CreateChangeSet", "cloudformation:ExecuteChangeSet"]) {
    assert.ok(may(policy, action, known["AWS::StackId"]), action);
    assert.equal(may(policy, action, "arn:aws:cloudformation:us-east-1:123456789012:stack/another/1"), false, action);
  }
  for (const action of ["cloudformation:UpdateStack", "cloudformation:DeleteStack", "cloudformation:SetStackPolicy"]) assert.equal(may(policy, action, known["AWS::StackId"], byCloudFormation), false, action);
  // It still changes neither itself nor the limit, whoever asks.
  assert.equal(may(policy, "iam:PutRolePolicy", at("iam", "role/harbor-update/prod/harbor-prod-DeployRole-X", ""), byCloudFormation), false);
  delete known["AWS::StackId"];
});

test("the update role can change what holds data and never delete it", () => {
  const own = { "aws:ResourceTag/harbor:install": "harbor-prod", ...byCloudFormation };
  for (const kind of ["HoldsOne", "HoldsMany"]) {
    const policy = say(where(t.Resources.DeployRole.Properties.Policies, "UpdatesItself", kind))[0].PolicyDocument;
    const pool = at("cognito-idp", "userpool/us-east-1_made-up"), copy = at("rds", "cluster-snapshot:harbor-prod-1");
    // The control: the same names and tags open what an update needs.
    for (const [action, on] of [["rds:ModifyDBCluster", at("rds", "cluster:harbor-prod")], ["rds:CreateDBClusterSnapshot", copy], ["cognito-idp:UpdateUserPool", pool], ["rds:DeleteDBInstance", at("rds", "db:harbor-prod-1")]]) assert.ok(may(policy, action, on, own), `${kind} ${action}`);
    for (const [action, on] of [
      ["rds:DeleteDBCluster", at("rds", "cluster:harbor-prod")], ["rds:DeleteDBClusterSnapshot", copy], ["rds:DeleteDBClusterAutomatedBackup", at("rds", "cluster-auto-backup:made-up")],
      ["cognito-idp:DeleteUserPool", pool],
      ...["files", "kept", "release"].map((b) => ["s3:DeleteBucket", say(t.Resources[{ files: "Files", kept: "Kept", release: "ReleaseBucket" }[b]].Properties.BucketName)]).map(([a, name]) => [a, `arn:aws:s3:::${name}`]),
    ]) assert.equal(may(policy, action, on, own), false, `${kind} ${action} ${on}`);
  }
});

test("only the updater of this install can take the update role", () => {
  const [trust, ...more] = say(t.Resources.DeployRole.Properties.AssumeRolePolicyDocument.Statement);
  assert.deepEqual([more.length, trust.Action, trust.Principal], [0, "sts:AssumeRole", { AWS: "arn:aws:iam::123456789012:root" }]);
  assert.deepEqual(trust.Condition, { ArnEquals: { "aws:PrincipalArn": "arn:aws:iam::123456789012:role/harbor-prod-updater" } });
  const { Path, RoleName } = say(t.Resources.UpdaterRole.Properties);
  assert.deepEqual([Path, RoleName], [undefined, "harbor-prod-updater"]);
  const update = (kind) => say(where(t.Resources.UpdaterRole.Properties.Policies, "UpdatesItself", kind)).find((p) => p.PolicyName === "update").PolicyDocument;
  for (const kind of ["HoldsOne", "HoldsMany"]) {
    assert.ok(may(update(kind), "sts:AssumeRole", at("iam", "role/harbor-update/prod/made-up", "")));
    // It starts nothing with its own rights, and hands no role to CloudFormation, which would keep it.
    for (const action of ["cloudformation:CreateChangeSet", "cloudformation:ExecuteChangeSet"]) assert.equal(may(update(kind), action, "made-up"), false, action);
  }
  for (const [id, r] of Object.entries(t.Resources)) if (r.Type === "AWS::IAM::Role" && id !== "DeployRole") assert.ok(!JSON.stringify(r.Properties.Policies).includes("iam:PassRole"), id);
});

test("nothing of the update role is left when the stack is deleted", () => {
  for (const id of ["DeployRole", "Boundary"]) assert.deepEqual([t.Resources[id].DeletionPolicy, t.Resources[id].UpdateReplacePolicy], [undefined, undefined], id);
  // Every role is limited by it, so AWS deletes it last.
  for (const [id, r] of Object.entries(t.Resources)) if (r.Type === "AWS::IAM::Role") assert.ok(JSON.stringify(r.Properties).includes('{"Ref":"Boundary"}'), id);
  // What a club wants to have afterwards does stay.
  assert.equal(t.Resources.Database.DeletionPolicy, "Snapshot");
  for (const id of ["Files", "Kept"]) assert.equal(t.Resources[id].DeletionPolicy, "RetainExceptOnCreate", id);
});
