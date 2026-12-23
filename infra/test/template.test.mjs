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
    if (id !== "DeployRole") assert.deepEqual(role.Properties.PermissionsBoundary, { "Fn::If": ["UpdatesItself", { Ref: "Boundary" }, { Ref: "RolesBoundary" }] }, id);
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

test("the web function can put a file in every folder it hands work over in", () => {
  const may = statements(t.Resources.ApiRole).filter((s) => [s.Action].flat().includes("s3:PutObject")).flatMap((s) => [s.Resource].flat()).map(text);
  for (const folder of ["jobs", "events", "updates/requests", "directory/requests", "payments/asks"]) assert.ok(may.some((r) => r.includes(`/${folder}/*`)), folder);
});

test("the worker can send the payments of a monthly run and take in the answers", () => {
  const may = (action) => statements(t.Resources.WorkerRole).filter((s) => [s.Action].flat().includes(action)).flatMap((s) => [s.Resource].flat()).map(text).join(" ");
  assert.ok(may("s3:PutObject").includes("/payments/asks/*"));
  assert.ok(may("s3:GetObject").includes("/payments/answers/*"));
});

test("photos can be stored, shown and replaced, and go with a copy of the demo", () => {
  const may = (role) => statements(t.Resources[role]).filter((s) => [s.Resource].flat().some((r) => text(r).includes("/photos/*"))).flatMap((s) => s.Action).toSorted();
  assert.deepEqual(may("ApiRole"), ["s3:DeleteObject", "s3:GetObject", "s3:PutObject"]);
  assert.deepEqual(may("KeeperRole"), ["s3:DeleteObject"]);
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
  const out = ["NatGateway", "InternetGateway", "Route", "VPCGatewayAttachment", "VPCPeeringConnection"].flatMap((kind) => of(`AWS::EC2::${kind}`));
  // The only ways out belong to the reader's own network, and are there only while it has a fixed address.
  assert.deepEqual(out.map(([id, r]) => [id, r.Condition]).toSorted(), ["ReaderEdgeOut", "ReaderGateway", "ReaderGatewayAttached", "ReaderInnerOut", "ReaderNat"].map((id) => [id, "HasReaderAddress"]));
  assert.ok(out.every(([, r]) => !/"(Network|Routes|Subnet1|Subnet2)"/.test(JSON.stringify(r.Properties))));
  const inside = of("AWS::Lambda::Function").filter(([, f]) => f.Properties.VpcConfig?.SubnetIds).map(([id]) => id).toSorted();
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
  assert.deepEqual(can("kms:Decrypt", "key").toSorted(), ["DirectoryRole", "ReaderRole"]);
  assert.deepEqual(can("s3:PutObject", "/directory/answers"), ["DirectoryRole"]);
  assert.deepEqual(can("cognito-idp:AdminCreateUser", "People"), ["DirectoryRole"]);
  assert.deepEqual(can("rds-db:connect", "harbor_app").includes("DirectoryRole"), false);
  assert.equal(t.Resources.Directory.Properties.VpcConfig, undefined);
});

test("only the reader holds the password of a club's current system, and it cannot reach Harbor's database", () => {
  const can = (action, on) => of("AWS::IAM::Role").filter(([id]) => id !== "DeployRole")
    .filter(([, r]) => statements(r).some((s) => s.Effect === "Allow" && [s.Action].flat().includes(action) && text(s.Resource).includes(on))).map(([id]) => id);
  assert.deepEqual(can("ssm:GetParameter", "/connections"), ["ReaderRole"]);
  assert.deepEqual(can("s3:PutObject", "/reading/answers"), ["ReaderRole"]);
  const own = statements(t.Resources.ReaderRole);
  assert.ok(!text(own).includes("rds-db") && !text(own).includes("/directory"));
  // What it handed over it cannot read again.
  assert.ok(own.filter((s) => [s.Action].flat().includes("s3:GetObject")).every((s) => !text(s.Resource).includes("/incoming")));
  assert.ok(!text(own.filter((s) => text(s.Action).includes("PutObject"))).includes("/jobs"));
});

test("an address that never changes is off unless asked for, and is whole when it is", () => {
  assert.equal(t.Parameters.ReaderAddress.Default, "off");
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "HasReaderAddress").map(([id]) => id);
  assert.ok(only.includes("ReaderNat") && only.includes("ReaderIp"));
  const loose = (value) => {
    if (Array.isArray(value)) return value.flatMap(loose);
    if (!value || typeof value !== "object") return [];
    if (value["Fn::If"]?.[0] === "HasReaderAddress") return loose(value["Fn::If"][2]);
    return [...(only.includes(value.Ref ?? value["Fn::GetAtt"]?.[0]) ? [value] : []), ...Object.values(value).flatMap(loose)];
  };
  for (const [id, r] of Object.entries(t.Resources)) if (r.Condition !== "HasReaderAddress") assert.deepEqual(loose(r.Properties), [], id);
  const [cond, on, off] = t.Resources.Reader.Properties.VpcConfig["Fn::If"];
  assert.deepEqual([cond, on.SubnetIds, off], ["HasReaderAddress", [{ Ref: "ReaderInnerSubnet" }], { Ref: "AWS::NoValue" }]);
  // The program learns the address from the stack, so it can only name one that is there.
  for (const id of ["Api", "Worker"]) assert.deepEqual(t.Resources[id].Properties.Environment.Variables.HARBOR_READER_ADDRESS, { "Fn::If": ["HasReaderAddress", { Ref: "ReaderIp" }, ""] });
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

test("the worker can take deliveries away, and a clock tells it to look for them", () => {
  const files = statements(t.Resources.WorkerRole).filter((s) => [s.Action].flat().includes("s3:DeleteObject"));
  assert.ok(files.some((s) => JSON.stringify(s.Resource).includes("/incoming/*")));
  assert.ok(files.every((s) => !JSON.stringify(s.Resource).includes("/moves/*")));
  assert.equal(t.Resources.Follow.Properties.Targets[0].Input, '{"job":"follow"}');
});

test("with a boundary from outside, nothing in the stack can change the stack", () => {
  assert.equal(t.Parameters.RolesBoundary.Default, "");
  assert.deepEqual(t.Conditions.UpdatesItself, { "Fn::Equals": [{ Ref: "RolesBoundary" }, ""] });
  for (const id of ["Boundary", "DeployRole"]) assert.equal(t.Resources[id].Condition, "UpdatesItself", id);
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    const always = role.Properties.Policies.filter((p) => p["Fn::If"]?.[0] !== "UpdatesItself").flatMap((p) => (p["Fn::If"]?.[1] ?? p).PolicyDocument.Statement);
    assert.ok(!always.some((s) => [s.Action].flat().some((a) => /^(cloudformation|iam):/.test(a))), id);
  }
  assert.deepEqual(t.Resources.Updater.Properties.Environment.Variables.DEPLOY_ROLE["Fn::If"][2], "");
  assert.equal(t.Resources.UpdateCheck.Properties.State["Fn::If"][2], "DISABLED");
});

test("the demo is off unless asked for, and leaves nothing of itself in a club's install", () => {
  assert.equal(t.Parameters.Demo.Default, "off");
  // A database that sleeps lets the first person at the door wait.
  assert.equal(t.Parameters.DatabaseMin.Default, "0.5");
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "IsDemo").map(([id]) => id).toSorted();
  assert.deepEqual(only, ["Hosted", "HostedHolding", "HostedPolicy", "HostedStuck", "Keep", "KeepAllowed", "Keeper", "KeeperFeed", "KeeperLog", "KeeperRole"]);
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

test("a demo has nothing that could reach a payment provider", () => {
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "IsForAClub").map(([id]) => id);
  for (const id of ["PaymentKeys", "Payments", "PaymentsHolding", "PaymentsPolicy", "PaymentsStuck", "Teller", "TellerFeed", "TellerLog", "TellerRole"]) assert.ok(only.includes(id), id);
  // Whatever names one of them stands behind the same condition, or the demo could not be made.
  const loose = (value) => {
    if (Array.isArray(value)) return value.flatMap(loose);
    if (!value || typeof value !== "object") return [];
    if (value["Fn::If"]?.[0] === "IsForAClub") return loose(value["Fn::If"][2]);
    const named = value.Ref ?? value["Fn::GetAtt"]?.[0];
    return [...(only.includes(named) ? [named] : []), ...Object.values(value).flatMap(loose)];
  };
  for (const [id, r] of Object.entries(t.Resources)) {
    if (r.Condition === "IsForAClub") continue;
    assert.deepEqual(loose(r.Properties), [], id);
    assert.ok(![r.DependsOn].flat().some((d) => only.includes(d)), id);
  }
  // The copies keep the books of the pretend provider, and they go with the copy.
  const may = (role) => JSON.stringify(t.Resources[role].Properties.Policies.filter((p) => p["Fn::If"]?.[0] === "IsDemo"));
  for (const role of ["ApiRole", "WorkerRole"]) assert.ok(may(role).includes("/payments/demo/*"), role);
  assert.ok(text(statements(t.Resources.KeeperRole)).includes("/payments/demo/*"));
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

test("a version that is not a release is refused", () => {
  assert.throws(() => build({ version: "latest", program: "x" }), /not a version/);
});

test("only the payments function reads the payment keys, and it cannot reach the database", () => {
  const readers = of("AWS::IAM::Role").filter(([id, role]) => id !== "DeployRole" && statements(role).some((s) => text(s.Resource).includes("PaymentKeys"))).map(([id]) => id);
  assert.deepEqual(readers, ["TellerRole"]);
  assert.equal(t.Resources.Teller.Properties.VpcConfig, undefined);
  assert.ok(!text(statements(t.Resources.TellerRole)).includes("rds-db"));
  assert.ok(!text(statements(t.Resources.DeployRole)).includes("secretsmanager:GetSecretValue"));
  assert.equal(t.Resources.PaymentKeys.Properties.SecretString, "{}");
});

test("only the courier sends email, and a signed copy cannot be deleted before its day", () => {
  const actions = (id) => statements(t.Resources[`${id}Role`]).filter((s) => s.Effect === "Allow").flatMap((s) => [s.Action].flat().map((a) => [a, text(s.Resource)]));
  for (const [id] of of("AWS::Lambda::Function")) assert.equal(actions(id).some(([a]) => a.startsWith("ses:")), id === "Courier", id);
  // The bucket of signed copies holds each until the day it was stored with, and no role may set that aside.
  const { Kept } = t.Resources;
  assert.equal(Kept.Properties.ObjectLockEnabled, true);
  assert.equal(Kept.Properties.VersioningConfiguration.Status, "Enabled");
  assert.deepEqual([Kept.DeletionPolicy, Kept.UpdateReplacePolicy], ["RetainExceptOnCreate", "Retain"]);
  assert.ok(!JSON.stringify(t).includes("BypassGovernanceRetention"));
  for (const [id] of of("AWS::Lambda::Function")) {
    for (const [a, where] of actions(id)) {
      if (a.startsWith("s3:DeleteObject") && /-kept-|documents\/(\*|signed)/.test(where)) assert.ok(id === "Worker" && /-kept-.*documents\/signed/.test(where) && !where.includes("-files-"), id);
    }
  }
  // Whatever a role is given, the boundary allows too, or it would fail only once it is used.
  const most = t.Resources.Boundary.Properties.PolicyDocument.Statement.flatMap((s) => [s.Action].flat());
  for (const a of ["ses:SendEmail", "sqs:ChangeMessageVisibility", "s3:PutObjectRetention", "s3:DeleteObjectVersion", "s3:ListBucketVersions"]) assert.ok(most.includes(a), a);
});

test("only this install's own bounces reach its courier", () => {
  const rule = t.Resources.MailRule.Properties;
  assert.deepEqual(rule.EventPattern.source, ["aws.ses"]);
  assert.match(text(rule.EventPattern.detail.mail.tags["ses:configuration-set"]), /harbor-\$\{Stage\}/);
  const says = t.Resources.OutgoingPolicy.Properties.PolicyDocument.Statement;
  assert.deepEqual(says.map((s) => s.Principal.Service), ["s3.amazonaws.com", "events.amazonaws.com"]);
  assert.match(text(says[1].Condition), /rule\/harbor-\$\{Stage\}-mail/);
  for (const id of ["Jobs", "Events", "UpdateRequests"]) assert.equal(t.Resources[`${id}Policy`].Properties.PolicyDocument.Statement.length, 1);
});
