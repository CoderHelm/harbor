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
      if (!may(policy, action, on, tags)) wrong.push(`${by[0]} asks about ${id}: ${action} on ${on}`);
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
