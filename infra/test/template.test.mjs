import assert from "node:assert/strict";
import { test } from "node:test";
import { build } from "../build.mjs";

const t = build({ version: "v1.2.3", program: "a".repeat(64) });
const of = (type) => Object.entries(t.Resources).filter(([, r]) => r.Type === type);
const statements = (role) => role.Properties.Policies.flatMap((p) => (p["Fn::If"]?.[1] ?? p).PolicyDocument.Statement);
const text = (v) => (typeof v === "string" ? v : JSON.stringify(v));

test("only the email has to be filled in", () => {
  const needed = Object.entries(t.Parameters).filter(([, p]) => p.Default === undefined).map(([n]) => n);
  assert.deepEqual(needed, ["AdminEmail"]);
  const shown = t.Metadata["AWS::CloudFormation::Interface"].ParameterGroups.flatMap((g) => g.Parameters);
  assert.deepEqual(shown.toSorted(), Object.keys(t.Parameters).toSorted());
});

test("the template fits CloudFormation's limits", () => {
  assert.ok(JSON.stringify(t).length < 900_000);
  assert.ok(Object.keys(t.Resources).length < 400);
  for (const [id, f] of of("AWS::Lambda::Function")) assert.ok(JSON.stringify(f.Properties.Environment).length < 4096, id);
});

test("every role of a function carries the boundary, and every function keeps its own log", () => {
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id !== "DeployRole") assert.deepEqual(role.Properties.PermissionsBoundary, { Ref: "Boundary" }, id);
  }
  for (const [id, f] of of("AWS::Lambda::Function")) assert.deepEqual(f.Properties.LoggingConfig, { LogGroup: { Ref: `${id}Log` } });
});

test("a role reaches everything only where AWS allows no narrower choice", () => {
  const open = { "ec2:CreateNetworkInterface": 1, "cloudformation:GetTemplateSummary": 1 };
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    for (const s of statements(role)) {
      if (s.Effect === "Allow" && [s.Resource].flat().includes("*")) assert.ok([s.Action].flat().some((a) => open[a]), `${id}: ${s.Action}`);
      assert.ok(![s.Action].flat().some((a) => a.includes("*")), `${id}: ${s.Action}`);
    }
  }
});

test("photos can be stored, shown and replaced, and go with a copy of the demo", () => {
  const may = (role) => statements(t.Resources[role]).filter((s) => [s.Resource].flat().some((r) => text(r).includes("/photos/*"))).flatMap((s) => s.Action).toSorted();
  assert.deepEqual(may("ApiRole"), ["s3:DeleteObject", "s3:GetObject", "s3:PutObject"]);
  assert.deepEqual(may("KeeperRole"), ["s3:DeleteObject"]);
});

test("names keep the account's number in an old install and leave it out of a new one", () => {
  const known = { "AWS::AccountId": "123456789012", "AWS::StackId": "arn:aws:cloudformation:us-east-1:123456789012:stack/harbor-prod/0a1b2c3d-1111-2222-3333-444455556666", Stage: "prod", "AWS::Region": "us-east-1", "AWS::Partition": "aws" };
  const say = (v, on) => {
    if (typeof v === "string") return v;
    const [[how, x]] = Object.entries(v);
    if (how === "Ref") return known[x];
    if (how === "Fn::If") { assert.equal(x[0], "AccountInNames"); return say(x[on ? 1 : 2], on); }
    if (how === "Fn::Join") return x[1].map((p) => say(p, on)).join(x[0]);
    if (how === "Fn::Split") return say(x[1], on).split(x[0]);
    if (how === "Fn::Select") return say(x[1], on)[x[0]];
    assert.equal(how, "Fn::Sub");
    const [words, its] = Array.isArray(x) ? x : [x, {}];
    return words.replace(/\$\{([^}]+)\}/g, (_, name) => (name in its ? say(its[name], on) : known[name]));
  };
  const names = (on) => [t.Resources.Files.Properties.BucketName, t.Resources.ReleaseBucket.Properties.BucketName, t.Resources.SignInDomain.Properties.Domain].map((n) => say(n, on));
  assert.deepEqual(names(true), ["harbor-prod-files-123456789012-0a1b2c3d", "harbor-prod-release-123456789012-0a1b2c3d", "harbor-prod-123456789012"]);
  assert.deepEqual(names(false), ["harbor-prod-files-0a1b2c3d", "harbor-prod-release-0a1b2c3d", "harbor-prod-0a1b2c3d"]);
  // An update does not ask, so without an answer the names stay.
  assert.equal(t.Parameters.AccountInNames.Default, "on");
  const policy = t.Resources.Api.Properties.Environment.Variables.HARBOR_MAY_CALL;
  assert.equal(say(policy, false), "https://harbor-prod-files-0a1b2c3d.s3.us-east-1.amazonaws.com");
});

test("the deploy role cannot loosen itself or the boundary", () => {
  const denied = statements(t.Resources.DeployRole).filter((s) => s.Effect === "Deny");
  const actions = denied.flatMap((s) => s.Action);
  for (const a of ["iam:PutRolePolicy", "iam:CreatePolicyVersion", "iam:DeleteRolePermissionsBoundary", "iam:SetDefaultPolicyVersion"]) assert.ok(actions.includes(a), a);
  // CloudFormation deletes a stack through the role that updated it, so that role has to outlast the stack.
  for (const id of ["DeployRole", "Boundary"]) {
    assert.equal(t.Resources[id].DeletionPolicy, "RetainExceptOnCreate", id);
    assert.equal(t.Resources[id].Properties.RoleName ?? t.Resources[id].Properties.ManagedPolicyName, undefined, id);
  }
  const make = statements(t.Resources.DeployRole).find((s) => [s.Action].flat().includes("iam:CreateRole"));
  assert.deepEqual(make.Condition, { StringEquals: { "iam:PermissionsBoundary": { Ref: "Boundary" } } });
});

test("functions that reach the database have no way out, and the others cannot reach it", () => {
  assert.equal(of("AWS::EC2::NatGateway").length + of("AWS::EC2::InternetGateway").length + of("AWS::EC2::Route").length, 0);
  const inside = of("AWS::Lambda::Function").filter(([, f]) => f.Properties.VpcConfig).map(([id]) => id).toSorted();
  assert.deepEqual(inside, ["Api", "Keeper", "Migrate", "Worker"]);
  assert.equal(t.Resources.DatabaseWriter.Properties.PubliclyAccessible, false);
});

test("staff are invited, and sign in with two steps", () => {
  const pool = t.Resources.People.Properties;
  assert.equal(pool.AdminCreateUserConfig.AllowAdminCreateUserOnly, true);
  // With OPTIONAL the hosted sign-in page never offers to set the second step up.
  assert.equal(pool.MfaConfiguration, "ON");
  // A passkey stands for both steps only while it has to check the person.
  assert.deepEqual([pool.UserPoolTier, pool.WebAuthnUserVerification, pool.WebAuthnFactorConfiguration], ["ESSENTIALS", "required", "MULTI_FACTOR_WITH_USER_VERIFICATION"]);
});

test("the database and the files outlive the stack", () => {
  assert.equal(t.Resources.Database.DeletionPolicy, "Snapshot");
  assert.equal(t.Resources.Database.UpdateReplacePolicy, "Snapshot");
  // Kept when an install is deleted, and not when it never finished.
  assert.equal(t.Resources.Files.DeletionPolicy, "RetainExceptOnCreate");
  assert.equal(t.Resources.Files.UpdateReplacePolicy, "Retain");
});

test("a bucket left by an earlier install is never in the way of a new one", () => {
  for (const [id, bucket] of of("AWS::S3::Bucket")) assert.ok(JSON.stringify(bucket.Properties.BucketName).includes("AWS::StackId"), id);
});

test("database changes run before the new program", () => {
  for (const id of ["Api", "Worker"]) assert.equal(t.Resources[id].DependsOn, "Migration");
  assert.ok(t.Resources.Migration.DependsOn.includes("DatabaseUsers"));
});

test("every request goes to Harbor, which checks it itself", () => {
  assert.deepEqual(of("AWS::ApiGatewayV2::Route").map(([, r]) => r.Properties.RouteKey), ["$default"]);
  assert.equal(of("AWS::ApiGatewayV2::Authorizer").length, 0);
});

test("only the directory function can read a client secret, and only it can answer for a directory", () => {
  const can = (action, on) => of("AWS::IAM::Role").filter(([id]) => id !== "DeployRole")
    .filter(([, r]) => statements(r).some((s) => s.Effect === "Allow" && [s.Action].flat().includes(action) && text(s.Resource).includes(on))).map(([id]) => id);
  assert.deepEqual(can("ssm:GetParameter", "/directory"), ["DirectoryRole"]);
  assert.deepEqual(can("kms:Decrypt", "key"), ["DirectoryRole"]);
  assert.deepEqual(can("s3:PutObject", "/directory/answers"), ["DirectoryRole"]);
  assert.deepEqual(can("cognito-idp:AdminCreateUser", "People"), ["DirectoryRole"]);
  assert.deepEqual(can("rds-db:connect", "harbor_app").includes("DirectoryRole"), false);
  assert.equal(t.Resources.Directory.Properties.VpcConfig, undefined);
});

test("whatever a role is given, the boundary allows", () => {
  const limit = t.Resources.Boundary.Properties.PolicyDocument.Statement.flatMap((s) => [s.Action].flat());
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    for (const a of statements(role).filter((s) => s.Effect === "Allow").flatMap((s) => [s.Action].flat())) assert.ok(limit.includes(a), `${id}: ${a}`);
  }
});

test("the sign-in settings are JSON, and hold no secret", () => {
  for (const [id, name] of [["Api", "HARBOR_SIGN_IN"], ["Directory", "HARBOR_PASSWORD_PAGE"]]) {
    const value = t.Resources[id].Properties.Environment.Variables[name]["Fn::Sub"];
    const read = JSON.parse([value].flat()[0].replace(/\$\{[^}]+\}/g, "x"));
    assert.ok(!JSON.stringify(read).includes("secret"));
    assert.ok((read.password ?? read).authorize_url.endsWith("/oauth2/authorize"));
  }
});

test("the demo is off unless asked for, and leaves nothing of itself in a club's install", () => {
  assert.equal(t.Parameters.Demo.Default, "off");
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "IsDemo").map(([id]) => id).toSorted();
  assert.deepEqual(only, ["Hosted", "HostedHolding", "HostedPolicy", "HostedStuck", "Keep", "KeepAllowed", "Keeper", "KeeperFeed", "KeeperLog", "KeeperRole", "SayAddress"]);
  // Whatever names one of them stands behind the same condition, or the stack would not be made.
  const loose = (value) => {
    if (Array.isArray(value)) return value.flatMap(loose);
    if (!value || typeof value !== "object") return [];
    if (value["Fn::If"]?.[0] === "IsDemo") return loose(value["Fn::If"][2]);
    const named = value.Ref ?? value["Fn::GetAtt"]?.[0];
    return [...(only.includes(named) ? [named] : []), ...Object.values(value).flatMap(loose)];
  };
  for (const [id, r] of Object.entries(t.Resources)) if (r.Condition !== "IsDemo") assert.deepEqual(loose(r.Properties), [], id);
  // Turning it on goes through the migration, which refuses a real club before anything else changes.
  assert.deepEqual(t.Resources.Migration.Properties.Demo, { Ref: "Demo" });
  for (const id of ["Api", "Worker", "Keeper"]) assert.equal(t.Resources[id].DependsOn, "Migration", id);
});

test("a zone in the account is enough for an address, and an own certificate still works", () => {
  const { Certificate, Record, RecordV6, Edge } = t.Resources;
  assert.equal(Certificate.Condition, "MakesCertificate");
  assert.deepEqual([Record.Condition, RecordV6.Condition], ["HasZone", "HasZone"]);
  const arn = Edge.Properties.DistributionConfig.ViewerCertificate["Fn::If"][1].AcmCertificateArn;
  assert.deepEqual(arn, { "Fn::If": ["MakesCertificate", { Ref: "Certificate" }, { Ref: "DomainCertificateArn" }] });
  const may = statements(t.Resources.DeployRole).find((s) => s.Action === "route53:ChangeResourceRecordSets");
  assert.ok(may.Condition["ForAllValues:StringLike"]);
});

test("the demo is told the address the edge saw, never one a visitor sent", () => {
  const handler = new Function(`${t.Resources.SayAddress.Properties.FunctionCode}; return handler;`)();
  const sent = { viewer: { ip: "192.0.2.7" }, request: { headers: { "x-harbor-address": { value: "10.0.0.1", multiValue: [{ value: "10.0.0.1" }, { value: "10.0.0.2" }] } } } };
  assert.deepEqual(handler(sent).headers["x-harbor-address"], { value: "192.0.2.7" });
});

test("a version that is not a release is refused", () => {
  assert.throws(() => build({ version: "latest", program: "x" }), /not a version/);
});
